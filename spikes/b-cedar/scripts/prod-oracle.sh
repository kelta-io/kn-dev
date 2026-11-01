#!/usr/bin/env bash
# Prod-clone half: runs the oracle with the generator production runs (f10ce99) on the prod
# fixtures (prod/out/fixtures, from scripts/prod-extract.py) -> prod/out/policies.
# With "snapshot", also runs the snapshot ef8810964 generator -> prod/out-snapshot/policies, to
# show what PR #2124 changed on real metadata.
# The deployed sources are copied from a reference checkout into prod/oracle/src (gitignored);
# KN_REF (default ~/GitHub/emf) is read with `git show` only.
set -euo pipefail
cd "$(dirname "$0")/.."
REF=${KN_REF:-$HOME/GitHub/emf}
REV=${KN_REF_REV:-f10ce99}
DST=prod/oracle/src/io/kelta/worker/service
mkdir -p "$DST"
for f in CerbosPolicyGenerator CustomRuleCel; do
  git -C "$REF" show "$REV:kelta-worker/src/main/java/io/kelta/worker/service/$f.java" > "$DST/$f.java"
done
git -C "$REF" rev-parse "$REV" > prod/oracle/REF
FIXTURES=$(ls prod/out/fixtures/*.json)
# shellcheck disable=SC2086
KN_ORACLE_SOURCES="oracle/src/io/kelta/spike/oracle/Oracle.java oracle/deployed prod/oracle/src" \
KN_ORACLE_BUILD=prod/oracle/build oracle/run.sh prod/out/policies $FIXTURES
if [ "${1:-}" = "snapshot" ]; then
  # shellcheck disable=SC2086
  KN_ORACLE_BUILD=prod/oracle/build-snapshot oracle/run.sh prod/out-snapshot/policies $FIXTURES
fi
