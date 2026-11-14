#!/usr/bin/env bash
# The run's secret scan (kn-dev spec p1/12 R24): gate.sh runs it in the runner container at the
# end of each run, before anything is uploaded, over everything the run wrote (the run directory,
# the suites' reports and test-results, the container logs it saved).
#
#   acceptance/gate/scan-secrets.sh <directory or file>…
#
# The secrets are the fixtures file's passwords and tokens (KN_GATE_SECRETS, ./fixtures.sh) and
# every access token ./env.sh minted for the run (KN_GATE_SECRETS.minted). Each is searched for as
# a fixed string in every file under the paths. Prints "secret-scan: a secret is in <file>" for
# each file that holds one (never the secret), and exits 1 when any does; 0 when none does; 2 on
# a usage error or a fixtures file that is missing or unsafe.
#
# Environment:
#   KN_GATE_SECRETS   required. The fixtures file: mode 0600, owned by this user. When the fixtures
#                     failed before writing it, only its inventory KN_GATE_SECRETS.minted exists:
#                     the scan then searches for what that holds (scan-output.py reads it).
set -euo pipefail
shopt -s inherit_errexit

die() { printf 'secret-scan: %s\n' "$1" >&2; exit 2; }

(($# > 0)) || die "usage: scan-secrets.sh <directory or file>..."
file="${KN_GATE_SECRETS:-}"
[[ -n "$file" ]] || die "KN_GATE_SECRETS does not name the fixtures file"
[[ -f "$file" || -f "$file.minted" ]] || die "KN_GATE_SECRETS does not name the fixtures file"
if [[ -f "$file" ]]; then
  [[ "$(stat -c '%a %u' "$file")" == "600 $(id -u)" ]] || die "$file must be mode 0600 and owned by $(id -un)"
fi
for path in "$@"; do [[ -e "$path" ]] || die "$path does not exist"; done

umask 077
patterns="$(mktemp -p "$(dirname "$file")" .scan.XXXXXX)"
trap 'rm -f "$patterns"' EXIT
# The values of the fixtures file's GATE_*PASSWORD and GATE_*_TOKEN lines, read as env.sh reads them,
# except GATE_PG_PASSWORD: the stack's database superuser password is its dev value, public in
# kn-dev's compose files and no secret of the run. It is also `postgres`, the name of the
# stack's database service, image and containers, so every run's images.json, verdict.json and
# container logs would hold it.
# shellcheck disable=SC1090  # the file fixtures.sh wrote
[[ ! -f "$file" ]] || (
  source "$file"
  for name in ${!GATE_@}; do
    [[ "$name" != GATE_PG_PASSWORD ]] || continue
    if [[ "$name" == *PASSWORD || "$name" == *_TOKEN ]] && [[ -n "${!name}" ]]; then printf '%s\n' "${!name}"; fi
  done
) >"$patterns"
# scan-output.py reads the dynamic inventory through O_NOFOLLOW and verifies its private
# ownership/mode/link count; an unreadable or unsafe inventory must not silently disappear.
[[ -s "$patterns" || ! -f "$file" ]] || die "$file holds no password or token"

python3 "$(dirname "${BASH_SOURCE[0]}")/scan-output.py" "$patterns" "$@"
