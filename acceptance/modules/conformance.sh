#!/usr/bin/env bash
# P4.15 — the conformance probes (kn-dev spec p4/15 C7, D3; spec p4/10 X2): the conformance kit
# `kn-conformance` (kn-sdk-rust) against each module target, one PASS line per check.
#
# The kit plays the platform: it serves its issuer's JWKS and a recording platform API on
# `--listen` and signs every call with keys it makes for that run and never writes. So each target
# is a module started to trust the kit (compose/modules.yaml, profile `conformance`), never a module
# the stack installed. Each target is one `kn-conformance run` in a container of the compose
# service `kn-conformance` (profile `kit`), on the stack's network as `kn-conformance`
# (`--use-aliases`): the name the targets' issuer names. A target's input fixtures (the module's
# own kn-conformance.json) reach the kit on its stdin, since its image has no shell and the
# daemon cannot see this checkout.
#
# Targets, in order (TARGETS selects some):
#   conformance-stub        kn-module-stub-conformance, main version, inputs/conformance-stub.json
#   conformance-stub-wasm   the same stub's wasm-only version (/wasm/kn-module.json), no inputs
#   kn-billing              kn-billing-conformance, inputs/kn-billing.json
#
# Each target's expected outcomes are conformance/<target>.json: every check the kit reports,
# `passed` or `skipped`. The probe prints
#   PASS <target> › <check>                         an expected pass that passed
#   INFO <target> › <check> skipped as declared     an expected skip that skipped (not a case)
#   FAIL <target> › <check>: <why>                  anything else: a failure, an error, an
#                                                   unknown status, an undeclared skip, a declared
#                                                   skip that ran, an expected check the kit did
#                                                   not report, a check the file does not list
#   FAIL <target> › the kit: <why>                  the kit exited non-zero or reported nothing
# and exits 1 on any FAIL. The gate list's count is the sum of the targets' expected passes.
#
# The kit's report holds no body, header value, token, key or fixture secret (spec p4/10 C31).
# Before the first target runs, every secret string in the input fixtures is registered in the
# run's secret inventory (REGISTER_SECRET), so the scan finds a leak of one.
#
# Environment:
#   COMPOSE           the stack's compose command (env.sh: the gate's), required
#   TARGETS           space-separated subset of the targets above (default: all)
#   REGISTER_SECRET   acceptance/gate/register-secret.mjs, or empty to register nothing (local)
#   KIT               the command that runs the kit with its arguments (default
#                     "$COMPOSE run --rm --no-deps -T --use-aliases kn-conformance"); tests stub it
#   RUN_TIMEOUT       seconds per target (default 180: three fit in the gate's probe timeout, 600)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DIR="$HERE/conformance"
: "${COMPOSE:?set COMPOSE: the compose command of the stack}"
KIT="${KIT:-$COMPOSE run --rm --no-deps -T --use-aliases kn-conformance}"
RUN_TIMEOUT="${RUN_TIMEOUT:-180}"
read -r -a kit <<<"$KIT"
ISSUER=http://kn-conformance:9000/api/modules
ALL_TARGETS=(conformance-stub conformance-stub-wasm kn-billing)
read -r -a targets <<<"${TARGETS:-${ALL_TARGETS[*]}}"

failed=0
fail() { printf 'FAIL   %s\n' "$1"; failed=1; }

# args <target>: the kit's arguments; inputs <target>: its input fixtures file, or nothing.
args() {
  local common=(run --listen 0.0.0.0:9000 --issuer "$ISSUER" --wait-seconds 120)
  case "$1" in
    conformance-stub)
      printf '%s\n' "${common[@]}" --target http://kn-module-stub-conformance:8080 \
        --manifest http://kn-module-stub-conformance:8080/.well-known/kn-module.json --fixtures /dev/stdin ;;
    conformance-stub-wasm)
      printf '%s\n' "${common[@]}" --manifest http://kn-module-stub-conformance:8080/wasm/kn-module.json ;;
    kn-billing)
      printf '%s\n' "${common[@]}" --target http://kn-billing-conformance:8080 \
        --manifest http://kn-billing-conformance:8080/.well-known/kn-module.json --fixtures /dev/stdin ;;
    *) return 1 ;;
  esac
}
inputs() {
  case "$1" in
    conformance-stub) printf '%s' "$DIR/inputs/conformance-stub.json" ;;
    kn-billing) printf '%s' "$DIR/inputs/kn-billing.json" ;;
  esac
}

for target in "${targets[@]}"; do
  args "$target" >/dev/null || { printf 'conformance: no target "%s"\n' "$target" >&2; exit 2; }
  [[ -f "$DIR/$target.json" ]] || { printf 'conformance: no %s\n' "$DIR/$target.json" >&2; exit 2; }
done

# Every secret string of the input fixtures (credentials, route signing secrets), registered once.
if [[ -n "${REGISTER_SECRET:-}" ]]; then
  for target in "${targets[@]}"; do
    file="$(inputs "$target")"
    [[ -n "$file" ]] || continue
    while IFS= read -r -d '' value; do
      printf '%s' "$value" | node "$REGISTER_SECRET" record \
        || { printf 'conformance: the secret inventory is incomplete\n' >&2; exit 1; }
    done < <(jq -j '[(.credentials // {})[] | .. | strings], [(.routes // {})[] | .sign.secret? // empty] | .[] | (. + "\u0000")' "$file")
  done
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

for target in "${targets[@]}"; do
  mapfile -t argv < <(args "$target")
  file="$(inputs "$target")"
  rc=0
  timeout -k 30 "$RUN_TIMEOUT" "${kit[@]}" "${argv[@]}" <"${file:-/dev/null}" >"$work/$target.out" 2>"$work/$target.err" || rc=$?
  # `<WORD> <check id>[  <detail>]`, one line per check (spec p4/10 C31).
  grep -E '^[A-Z]+ +[a-z]+\.[a-z0-9-]+( |$)' "$work/$target.out" | awk '{print $1 "\t" $2}' >"$work/$target.tsv" || true
  report="$(jq -R -s -c 'split("\n") | map(select(. != "") | split("\t")) | map({key: .[1], value: .[0]}) | group_by(.key) | map({key: .[0].key, value: (map(.value))}) | from_entries' "$work/$target.tsv")"
  jq -r --arg t "$target" --argjson got "$report" '
    .checks as $want
    | (($want | keys_unsorted[]) as $id
       | ($want[$id]) as $w
       | ($got[$id] // []) as $g
       | if ($g | length) == 0 then "FAIL\t\($t) › \($id): the kit did not report it"
         elif ($g | length) > 1 then "FAIL\t\($t) › \($id): reported \($g | length) times"
         elif $w == "passed" and $g[0] == "PASS" then "PASS\t\($t) › \($id)"
         elif $w == "skipped" and $g[0] == "SKIP" then "INFO\t\($t) › \($id) skipped as declared"
         elif $w == "skipped" then "FAIL\t\($t) › \($id): declared skipped, the kit reported \($g[0])"
         elif $g[0] == "SKIP" then "FAIL\t\($t) › \($id): skipped, which the target does not declare"
         elif $g[0] == "FAIL" or $g[0] == "ERROR" then "FAIL\t\($t) › \($id): the kit reported \($g[0])"
         else "FAIL\t\($t) › \($id): unknown status \($g[0])" end),
      (($got | keys[]) as $k
       | select(($want | has($k)) | not)
       | "FAIL\t\($t) › \($k): the kit reported it, \($t).json does not list it")
  ' "$DIR/$target.json" >"$work/$target.lines"
  while IFS=$'\t' read -r word rest; do
    case "$word" in
      PASS) printf 'PASS   %s\n' "$rest" ;;
      INFO) printf 'INFO   %s\n' "$rest" ;;
      *) fail "$rest" ;;
    esac
  done <"$work/$target.lines"
  if [[ ! -s "$work/$target.tsv" ]]; then
    fail "$target › the kit: reported no check (exit $rc): $(tail -n 1 "$work/$target.err" | cut -c1-200)"
  elif ((rc != 0)); then
    fail "$target › the kit: exit $rc"
  fi
done

exit "$failed"
