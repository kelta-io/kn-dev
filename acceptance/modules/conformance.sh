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
# Targets, in order (TARGETS selects some; the default is the first three):
#   conformance-stub        kn-module-stub-conformance, main version, inputs/conformance-stub.json
#   conformance-stub-wasm   the same stub's wasm-only version (/wasm/kn-module.json), no inputs
#   kn-billing              kn-billing-conformance, inputs/kn-billing.json
#   kn-notify               kn-notify-conformance, a native module (--native kn-notify; spec p4/15
#                           C6), on the split gate stack only (compose/overlays/split.p4.gate.yaml). Its
#                           manifest is inputs/kn-notify/ (kn-notify's vendored kn-module.json and
#                           kn-package.json: a native module serves none). Before its run the probe
#                           copies tenant A's row into the replica's own database, recreates the
#                           replica so it reads the platform's settings as they are now, and seeds a
#                           volume with the manifest, the fixtures (tenant A, whose tenant check the
#                           calls must pass) and the replica's internal token, which the kit's
#                           native JWKS route requires (`docker cp` into a never-started container,
#                           as module-conformance.yml does: the kit image has no shell).
#   kn-mcp, kn-observability
#                           the Phase 5 native modules (--native; kn-dev spec p5/23 C9), against
#                           their twins kn-mcp-conformance and kn-observability-conformance on the
#                           split gate stack only (compose/overlays/split.p5.gate.yaml): each split binary
#                           reads core's internal API for its settings and tenant check, which the
#                           kit does not serve. Each trusts the kit's issuer and its native JWKS.
#                           The manifest is inputs/<target>/ (the module's kn-module.json and
#                           kn-package.json); the fixtures are
#                           inputs/<target>.json (the module's own kn-conformance.json) with tenant
#                           A added, whose tenant check the twin makes at core. Before its run the
#                           probe recreates the twin and seeds a volume as for kn-notify.
#   kn-alerting, kn-support, kn-campaigns
#                           the Phase 6 tenant modules (http; kn-dev spec p6/11 C6, C9), against
#                           their twins kn-alerting-conformance, kn-support-conformance and
#                           kn-campaigns-conformance (compose/modules.yaml, profile `conformance`),
#                           inputs/<target>.json (the module's own kn-conformance.json). The gate
#                           list runs each alone (TARGETS=kn-alerting, TARGETS=kn-support,
#                           TARGETS=kn-campaigns).
#   kn-files                the Phase 6 native platform module (--native kn-files; spec p6/11 C6),
#                           against kn-files-conformance on the split gate stack only
#                           (compose/overlays/split.p6.gate.yaml), prepared as kn-mcp's twin is; run by
#                           ./conformance-files.sh.
#
# Each target's expected outcomes are conformance/<target>.json: every check the kit reports,
# `passed` or `skipped`. Its optional `kitArgs` are appended to the kit's arguments, as the module's
# own conformance.yml passes them (kn-support: `--skip` of three checks the kit then never reports).
# The probe prints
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
#   TARGETS           space-separated subset of the targets above (default: the first three)
#   REGISTER_SECRET   acceptance/gate/register-secret.mjs, or empty to register nothing (local)
#   KIT               the command that runs the kit with its arguments (default
#                     "$COMPOSE run --rm --no-deps -T --use-aliases kn-conformance"); tests stub it
#   TENANT_SLUG, MODULE_ISSUER, PGHOST, PGPORT, PGDATABASE, ADMIN_USER, ADMIN_PASSWORD
#                     kn-notify only: tenant A's slug, the platform's module issuer
#                     ({platform.public-base-url}/api/modules) and the stack's database as its
#                     superuser (env.sh kn-conformance-notify)
#   NOTIFY_DATABASE   kn-notify only: the replica's database (default kn_notify_conformance)
#   TENANT_ID         kn-mcp, kn-observability and kn-files: tenant A's id (with TENANT_SLUG; env.sh
#                     kn-conformance-p5)
#   RUN_TIMEOUT       seconds per target (default 180: three fit in the gate's probe timeout, 600)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DIR="$HERE/conformance"
: "${COMPOSE:?set COMPOSE: the compose command of the stack}"
KIT="${KIT:-$COMPOSE run --rm --no-deps -T --use-aliases kn-conformance}"
RUN_TIMEOUT="${RUN_TIMEOUT:-180}"
read -r -a kit <<<"$KIT"
ISSUER=http://kn-conformance:9000/api/modules
DEFAULT_TARGETS=(conformance-stub conformance-stub-wasm kn-billing)
read -r -a targets <<<"${TARGETS:-${DEFAULT_TARGETS[*]}}"
NOTIFY_DIR=/run/kn-conformance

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
    kn-notify)
      # Run as the platform's own issuer: the replica checks `iss` against the setting.
      printf '%s\n' run --listen 0.0.0.0:9000 --issuer "${MODULE_ISSUER:-}" --wait-seconds 120 \
        --native kn-notify --target http://kn-notify-conformance:8081/modules/kn-notify \
        --manifest "$NOTIFY_DIR/manifest" --fixtures "$NOTIFY_DIR/fixtures.json" \
        --internal-token-file "$NOTIFY_DIR/internal-token" ;;
    kn-alerting | kn-support | kn-campaigns)
      printf '%s\n' "${common[@]}" --target "http://$1-conformance:8080" \
        --manifest "http://$1-conformance:8080/.well-known/kn-module.json" --fixtures /dev/stdin ;;
    kn-mcp | kn-observability | kn-files)
      printf '%s\n' "${common[@]}" --native "$1" --target "http://$1-conformance:8080/modules/$1" \
        --manifest "$NOTIFY_DIR/manifest" --fixtures "$NOTIFY_DIR/fixtures.json" \
        --internal-token-file "$NOTIFY_DIR/internal-token" ;;
    *) return 1 ;;
  esac
}
inputs() {
  case "$1" in
    conformance-stub) printf '%s' "$DIR/inputs/conformance-stub.json" ;;
    kn-billing) printf '%s' "$DIR/inputs/kn-billing.json" ;;
    kn-mcp | kn-observability | kn-files | kn-alerting | kn-support | kn-campaigns) printf '%s' "$DIR/inputs/$1.json" ;;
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
notify_volume=""
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
cleanup() {
  local rc=$?
  [[ -z "$notify_volume" ]] || docker volume rm -f "$notify_volume" >/dev/null 2>&1 || true
  rm -rf "$work"
  [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1
}
trap cleanup EXIT

# stack_config: the stack's resolved compose file, with the profiles of the kit (`kit`) and of the
# twins (`conformance`) active: `compose config` leaves out every service of an inactive profile,
# so without them the kit's image and the twins' tokens are missing (gate run 44630620541).
stack_config() {
  COMPOSE_PROFILES=kit,conformance $COMPOSE config --format json
}

# notify_prepare: tenant A's row in the replica's database, the replica recreated, and the volume
# of the kit's native inputs; prints why on failure.
notify_prepare() {
  local db="${NOTIFY_DATABASE:-kn_notify_conformance}" tenant token image seed
  local name
  for name in TENANT_SLUG MODULE_ISSUER PGHOST ADMIN_USER ADMIN_PASSWORD; do
    [[ -n "${!name:-}" ]] || { printf 'set %s' "$name"; return 1; }
  done
  [[ "$MODULE_ISSUER" == */api/modules ]] || { printf 'MODULE_ISSUER does not end with /api/modules'; return 1; }
  export PGUSER="$ADMIN_USER" PGPASSWORD="$ADMIN_PASSWORD"
  local platform_db="${PGDATABASE:-kelta_next}"
  # On stdin, not -c: psql interpolates :'slug' only in a script it reads, never in -c's text.
  tenant="$(psql -X -v ON_ERROR_STOP=1 -d "$platform_db" -tA -v slug="$TENANT_SLUG" \
    <<<"SELECT id FROM public.tenant WHERE slug = :'slug'" 2>&1)" || { printf 'tenant lookup: %s' "${tenant:0:200}"; return 1; }
  [[ "$tenant" =~ ^[0-9a-f-]{36}$ ]] || { printf 'no tenant %s' "$TENANT_SLUG"; return 1; }
  # The same core migrations made both schemas, so the row copies column for column.
  if [[ "$(psql -X -d "$db" -tA -c "SELECT count(*) FROM public.tenant WHERE id = '$tenant'")" != 1 ]]; then
    psql -X -v ON_ERROR_STOP=1 -d "$platform_db" -c "COPY (SELECT * FROM public.tenant WHERE id = '$tenant') TO STDOUT" \
      | psql -X -v ON_ERROR_STOP=1 -d "$db" -c "COPY public.tenant FROM STDIN" >/dev/null \
      || { printf 'copying tenant %s into %s failed' "$TENANT_SLUG" "$db"; return 1; }
  fi
  $COMPOSE up -d --no-deps --force-recreate --wait --wait-timeout 180 kn-notify-conformance >/dev/null 2>"$work/notify-up.err" \
    || { printf 'kn-notify-conformance is not ready: %s' "$(tail -n 1 "$work/notify-up.err" | cut -c1-200)"; return 1; }
  stack_config >"$work/config.json" || { printf 'compose config failed'; return 1; }
  token="$(jq -r '.services["kn-notify-conformance"].environment.KN_INTERNAL_TOKEN // empty' "$work/config.json")"
  image="$(jq -r '.services["kn-conformance"].image // empty' "$work/config.json")"
  [[ -n "$token" && -n "$image" ]] || { printf 'no kn-notify-conformance token or kn-conformance image in the stack'; return 1; }
  rm -rf "$work/native"
  mkdir -p "$work/native/manifest"
  cp "$DIR/inputs/kn-notify/kn-module.json" "$DIR/inputs/kn-notify/kn-package.json" "$work/native/manifest/"
  jq -n --arg id "$tenant" --arg slug "$TENANT_SLUG" '{version: 1, tenant: {id: $id, slug: $slug}}' >"$work/native/fixtures.json"
  native_seed "$token" "$image" kn-conformance-notify
}

# native_seed <token> <kit image> <volume prefix>: the kit's native inputs ($work/native: the manifest and the
# fixtures, plus the internal token) in a fresh volume; prints why on failure.
native_seed() {
  local seed
  printf '%s' "$1" >"$work/native/internal-token"
  chmod -R a+rX "$work/native"
  [[ -z "$notify_volume" ]] || docker volume rm -f "$notify_volume" >/dev/null 2>&1 || true
  notify_volume="$3-$$-$RANDOM"
  seed="$notify_volume-seed"
  docker volume create "$notify_volume" >/dev/null \
    && docker create --name "$seed" -v "$notify_volume:/t" "$2" >/dev/null \
    && docker cp "$work/native/." "$seed:/t/" >/dev/null \
    || { docker rm -f "$seed" >/dev/null 2>&1; printf 'seeding the kit volume failed'; return 1; }
  # The volume holds the inputs once the copy is done. Removing the stopped seed container is
  # cleanup: a daemon that cannot drop its filesystem at once (ZFS "dataset is busy") fails the
  # removal, not the seed, so it is tried again and never counted.
  docker rm "$seed" >/dev/null 2>&1 || { sleep 2; docker rm -f "$seed" >/dev/null 2>&1; } || true
}

# twin_prepare <target>: the twin recreated (it reads the platform's settings as they are now),
# and the kit's native inputs: the module's manifest copy, its fixtures with tenant A, and the
# internal token the twin sends to the kit's JWKS route; prints why on failure.
twin_prepare() {
  local twin="$1-conformance" token image name tenant
  for name in TENANT_ID TENANT_SLUG; do
    [[ -n "${!name:-}" ]] || { printf 'set %s' "$name"; return 1; }
  done
  # Gate fixtures carry the record API's tnt wire id; the native kit signs internal UUID claims.
  # Local invocations can also supply the stored UUID directly, as before.
  tenant="$TENANT_ID"
  if [[ ! "$tenant" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]]; then
    tenant="$(node --input-type=module -e '
      import { pathToFileURL } from "node:url";
      const [codec, id] = process.argv.slice(1);
      const { storedId } = await import(pathToFileURL(codec));
      process.stdout.write(storedId("tnt", id));
    ' "$HERE/../support/wire.ts" "$tenant" 2>/dev/null)" || { printf 'TENANT_ID is not a tenant id'; return 1; }
  fi
  $COMPOSE up -d --no-deps --force-recreate --wait --wait-timeout 180 "$twin" >/dev/null 2>"$work/twin-up.err" \
    || { printf '%s is not ready: %s' "$twin" "$(tail -n 1 "$work/twin-up.err" | cut -c1-200)"; return 1; }
  stack_config >"$work/config.json" || { printf 'compose config failed'; return 1; }
  token="$(jq -r --arg s "$twin" '.services[$s].environment.KN_INTERNAL_TOKEN // empty' "$work/config.json")"
  image="$(jq -r '.services["kn-conformance"].image // empty' "$work/config.json")"
  [[ -n "$token" && -n "$image" ]] || { printf 'no %s token or kn-conformance image in the stack' "$twin"; return 1; }
  rm -rf "$work/native"
  mkdir -p "$work/native"
  cp -R "$DIR/inputs/$1" "$work/native/manifest"
  jq --arg id "$tenant" --arg slug "$TENANT_SLUG" '. + {tenant: {id: $id, slug: $slug}}' \
    "$DIR/inputs/$1.json" >"$work/native/fixtures.json" || { printf 'inputs/%s.json does not parse' "$1"; return 1; }
  native_seed "$token" "$image" "kn-conformance-$1"
}

for target in "${targets[@]}"; do
  argv=()
  while IFS= read -r arg; do argv+=("$arg"); done < <(args "$target")
  file="$(inputs "$target")"
  rc=0
  run=("${kit[@]}")
  # The target file's extra kit arguments (kitArgs), after the target's own.
  while IFS= read -r arg; do argv+=("$arg"); done < <(jq -r '(.kitArgs // [])[]' "$DIR/$target.json")
  if [[ "$target" == kn-notify || "$target" == kn-mcp || "$target" == kn-observability || "$target" == kn-files ]]; then
    # In this shell, not a subshell: the volume's name must reach cleanup.
    if [[ "$target" == kn-notify ]]; then prepare=(notify_prepare); else prepare=(twin_prepare "$target"); fi
    if ! "${prepare[@]}" >"$work/native.why"; then
      fail "$target › the kit: $(head -c 300 "$work/native.why")"
      continue
    fi
    # The kit reads the fixtures from the volume, not stdin.
    file=
    # The volume, read-only, before the service name (`compose run` takes options first).
    run=("${kit[@]:0:${#kit[@]}-1}" -v "$notify_volume:$NOTIFY_DIR:ro" "${kit[${#kit[@]}-1]}")
  fi
  timeout -k 30 "$RUN_TIMEOUT" "${run[@]}" ${argv[@]+"${argv[@]}"} <"${file:-/dev/null}" >"$work/$target.out" 2>"$work/$target.err" || rc=$?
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

FINISHED=1
exit "$failed"
