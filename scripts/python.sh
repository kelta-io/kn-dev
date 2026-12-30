#!/usr/bin/env bash
# Runs Python as CI does, on macOS and Linux: 3.11 or newer (tomllib) with the pinned packages of
# requirements-distribution.txt. macOS's own python3 is 3.9 and has neither. The packages live in
# .venv-scripts at the repository's root (gitignored), made at the first run and again when the
# requirements change. The tests start `python3` themselves, so it is first on PATH.
#
#   scripts/python.sh scripts/affected.py --base origin/main
#   scripts/python.sh -m unittest discover -s scripts -p 'test_*.py'
#   scripts/python.sh --run scripts/gate_test.sh        # any other command, with the same PATH
#
# KN_PYTHON names the interpreter to build from (default: the first python3 new enough).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
venv="$root/.venv-scripts"
requirements="$root/scripts/requirements-distribution.txt"

if ! cmp -s "$requirements" "$venv/requirements.txt"; then
  python=
  for candidate in ${KN_PYTHON:-python3 python3.14 python3.13 python3.12 python3.11}; do
    if "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 11))' 2>/dev/null; then python="$candidate"; break; fi
  done
  [[ -n "$python" ]] || { echo "python.sh: needs Python 3.11 or newer (macOS: brew install python3; or set KN_PYTHON)" >&2; exit 78; }
  "$python" -m venv --clear "$venv"
  "$venv/bin/python" -m pip install --quiet --disable-pip-version-check --require-hashes -r "$requirements" >&2
  cp "$requirements" "$venv/requirements.txt"
fi

export PATH="$venv/bin:$PATH"
if [[ "${1:-}" == --run ]]; then shift; exec "$@"; fi
exec "$venv/bin/python" "$@"
