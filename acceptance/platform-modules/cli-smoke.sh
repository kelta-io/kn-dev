#!/usr/bin/env bash
# P5.23 — the CLI smoke (kn-dev spec p5/23 C10, D4): the pinned `kelta` binary, end to end, against
# the gate stack.
#
# The suite's cases call a CLI built from this checkout; this probe proves the shipped file. It
# reads the stack's `/cli/manifest.json` through the edge (spec p5/19), downloads the file it names
# for CLI_TARGET, and checks the file's SHA-256 and size against the distribution's pin
# (KN_CLI_PINNED_FILES), not against the manifest it was served with. Then the downloaded binary
# signs in with `auth login --with-token` (a PAT read from stdin), with the file store and a HOME
# of its own under WORK_ROOT, runs one read command of each group with `--output json`, and signs
# out. No KN_* variable of the caller reaches the binary.
#
# Steps, one line each (8 PASS lines when every step passes):
#   PASS   cli-smoke › download <target> (sha256 and size as pinned)
#   PASS   cli-smoke › auth login --with-token
#   PASS   cli-smoke › config permissions list           (spec p5/20; a read-only type every tenant has)
#   PASS   cli-smoke › records list users                (spec p5/21 C20: users are records)
#   PASS   cli-smoke › flow-runs list                    (spec p5/21)
#   PASS   cli-smoke › audit events                      (spec p5/21; the audit group has no `list`)
#   PASS   cli-smoke › docs                              (spec p5/22)
#   PASS   cli-smoke › auth logout
# A step that fails prints `FAIL   cli-smoke › <step>: <why>`: a failed download, a size or digest
# other than the pin's, a non-zero exit (with the CLI's error code, never its text), an answer that
# is not JSON, a JSON answer without the step's expected field, or an output that holds the PAT.
# A failed download or sign-in stops the probe (every later step needs it); after a sign-in, the
# sign-out always runs. The script exits 1 on any FAIL, 2 on a missing variable.
#
# The PAT is registered in the run's secret inventory (REGISTER_SECRET) before anything else
# runs, and it is never printed: it reaches the binary on stdin only, and a failure prints no
# command output.
#
# Environment:
#   API_BASE_URL         required. Tenant A's base URL, `<edge origin>/<slug>` (as the suite's cases)
#   CLI_PAT              required. A PAT of tenant A's admin (env.sh mints it)
#   KN_CLI_PINNED_FILES  required. `distribution.py get images.kn-cli.files`, by content:
#                        `{"<target>": {"sha256": "…", "size": n}, …}`
#   REGISTER_SECRET      acceptance/gate/register-secret.mjs, or empty to register nothing (local)
#   CLI_ORIGIN           where `/cli/` is served (default: API_BASE_URL's origin, the edge)
#   CLI_TARGET           the file to fetch and run (default the runner's: linux-x64, or
#                        linux-arm64 on an arm64 runner)
#   WORK_ROOT            the parent of the probe's private directory (HOME, the file store, the
#                        PAT); the gate passes its secrets tmpfs (default: TMPDIR, else /tmp)
#   BIN_ROOT             the parent of the downloaded binary's own directory (default: TMPDIR, else
#                        /tmp). Never WORK_ROOT: the gate's secrets tmpfs is mounted noexec, where the
#                        binary cannot run (exit 126, gate run 44630620541). The binary is no secret.
#   CLI_TIMEOUT          seconds per command and per download (default 120)
set -uo pipefail

for name in API_BASE_URL CLI_PAT KN_CLI_PINNED_FILES; do
  [[ -n "${!name:-}" ]] || { printf 'cli-smoke: set %s (see the header)\n' "$name" >&2; exit 2; }
done
BASE_URL="${API_BASE_URL%/}"
ORIGIN="${CLI_ORIGIN:-$(sed -E 's#^(https?://[^/]+).*$#\1#' <<<"$BASE_URL")}"
ORIGIN="${ORIGIN%/}"
case "$(uname -m)" in aarch64 | arm64) runner_target=linux-arm64 ;; *) runner_target=linux-x64 ;; esac
TARGET="${CLI_TARGET:-$runner_target}"
TIMEOUT="${CLI_TIMEOUT:-120}"
FILE="kelta-$TARGET"

# Registered first: nothing below may see the PAT before the inventory holds it.
if [[ -n "${REGISTER_SECRET:-}" ]]; then
  printf '%s' "$CLI_PAT" | node "$REGISTER_SECRET" record \
    || { printf 'cli-smoke: the secret inventory is incomplete\n' >&2; exit 1; }
fi

failed=0
pass() { printf 'PASS   cli-smoke › %s\n' "$1"; }
fail() { printf 'FAIL   cli-smoke › %s: %s\n' "$1" "$2"; failed=1; }

work="$(mktemp -d "${WORK_ROOT:-${TMPDIR:-/tmp}}/kn-cli-smoke.XXXXXX")" \
  || { printf 'cli-smoke: cannot make a directory under %s\n' "${WORK_ROOT:-${TMPDIR:-/tmp}}" >&2; exit 2; }
chmod 700 "$work"
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
trap 'rc=$?; rm -rf "$work"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT
mkdir -m 700 "$work/home"
bindir="$(mktemp -d "${BIN_ROOT:-${TMPDIR:-/tmp}}/kn-cli-smoke-bin.XXXXXX")" \
  || { printf 'cli-smoke: cannot make a directory under %s\n' "${BIN_ROOT:-${TMPDIR:-/tmp}}" >&2; exit 2; }
trap 'rc=$?; rm -rf "$work" "$bindir"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT
BIN="$bindir/kelta"

# --- download ---------------------------------------------------------------------------------
download() {
  local step="download $FILE" pinned want_sha want_size manifest path got_sha got_size
  pinned="$(jq -ce --arg t "$TARGET" '.[$t] | select(type == "object")' <<<"$KN_CLI_PINNED_FILES" 2>/dev/null)" \
    || { fail "$step" "KN_CLI_PINNED_FILES has no $TARGET entry"; return 1; }
  want_sha="$(jq -r '.sha256 // empty' <<<"$pinned")"
  want_size="$(jq -r '.size // empty' <<<"$pinned")"
  [[ "$want_sha" =~ ^[0-9a-f]{64}$ && "$want_size" =~ ^[0-9]+$ ]] \
    || { fail "$step" "the pin of $TARGET has no sha256 or size"; return 1; }
  if ! manifest="$(curl -fsS --max-time "$TIMEOUT" "$ORIGIN/cli/manifest.json" 2>&1)"; then
    fail "$step" "GET /cli/manifest.json: ${manifest:0:200}"; return 1
  fi
  path="$(jq -r --arg t "$TARGET" '.targets[$t].path // empty' <<<"$manifest" 2>/dev/null)"
  [[ "$path" == /cli/releases/*/"$FILE" && "$path" != *..* ]] \
    || { fail "$step" "the manifest names no file under /cli/releases/ for $TARGET"; return 1; }
  local err
  if ! err="$(curl -fsS --max-time "$TIMEOUT" -o "$BIN" "$ORIGIN$path" 2>&1)"; then
    fail "$step" "GET $path: ${err:0:200}"; return 1
  fi
  got_size="$(($(wc -c <"$BIN")))"
  [[ "$got_size" == "$want_size" ]] \
    || { fail "$step" "size $got_size, pinned $want_size"; return 1; }
  got_sha="$(sha256sum "$BIN" | cut -d' ' -f1)"
  [[ "$got_sha" == "$want_sha" ]] \
    || { fail "$step" "sha256 $got_sha, pinned $want_sha"; return 1; }
  chmod 700 "$BIN"
  pass "$step (sha256 and size as pinned)"
}

# --- one CLI step -----------------------------------------------------------------------------
# step <name> <jq check> <stdin file or -> <argument>…: runs the binary with `--output json`; passes
# when it exits 0, prints JSON, the check is true, and nothing it printed holds the PAT.
step() {
  local name="$1" check="$2" input="$3" code
  shift 3
  local out="$work/out" err="$work/err"
  [[ "$input" == - ]] && input=/dev/null
  env -u KN_BASE_URL -u KN_API_TOKEN -u KN_PROFILE -u KN_CONFIG_DIR -u KN_CREDENTIAL_STORE \
    -u XDG_CONFIG_HOME -u CLI_PAT -u REGISTER_SECRET \
    HOME="$work/home" KN_CREDENTIAL_STORE=file KN_UPDATE_CHECK=0 \
    timeout "$TIMEOUT" "$BIN" "$@" --output json <"$input" >"$out" 2>"$err"
  code=$?
  if grep -qF -- "$CLI_PAT" "$out" "$err"; then
    fail "$name" "the output holds the PAT"; return 1
  fi
  if ((code != 0)); then
    local why
    why="$(grep '^{' "$err" | tail -n 1 | jq -r '.errors[0] | "\(.code // "-") \(.status // "")"' 2>/dev/null)"
    ((code == 124)) && why="timed out after ${TIMEOUT}s"
    fail "$name" "exit $code${why:+ ($why)}"; return 1
  fi
  if ! jq -e . "$out" >/dev/null 2>&1; then
    fail "$name" "the answer is not JSON"; return 1
  fi
  if ! jq -e "$check" "$out" >/dev/null 2>&1; then
    fail "$name" "the answer has no $check"; return 1
  fi
  pass "$name"
}

download || exit 1

printf '%s\n' "$CLI_PAT" >"$work/pat"
chmod 600 "$work/pat"
if ! step "auth login --with-token" '.method == "pat" and (.profile | type == "string")' "$work/pat" \
  auth login --base-url "$BASE_URL" --with-token; then
  rm -f "$work/pat"
  exit 1
fi
rm -f "$work/pat"

step "config permissions list" 'type == "array" and length > 0 and all(.[]; .key | type == "string")' - \
  config permissions list
step "records list users" '.data | type == "array" and length > 0' - records list users
step "flow-runs list" '.data | type == "array"' - flow-runs list
step "audit events" '.data | type == "array"' - audit events
step "docs" '.topics | type == "array" and any(.[]; .topic == "agent")' - docs
step "auth logout" '.hadSession == true and (.profile | type == "string")' - auth logout

FINISHED=1
exit "$failed"
