#!/usr/bin/env bash
# Run before every push (kn-dev .claude/docs/ci.md → Before every push): the CI checks that fail
# in seconds but that CI reports only after its 30-minute run. Format, the two wiring greps of
# kn-dev's rust-ci.yml, clippy, and nextest's `fast` profile (.config/nextest.toml): the static
# checks of generated files, snapshots and source scans. No database, NATS or Docker.
#
#   scripts/precheck.sh            # everything
#   PRECHECK_JOBS=4 scripts/precheck.sh
#
# It does not replace the tests of the crates you changed, nor `/verify`.
set -euo pipefail

cd "$(dirname "$0")/.."
jobs=${PRECHECK_JOBS:-8}
failed=()

step() { printf '\n== %s\n' "$1"; }

hint() {
  cat >&2 <<'EOF'

A fast test failed. The usual fixes:
  - generated schemas or docs:  KN_UPDATE_DOCS=1 cargo nextest run --profile fast
                                (then publish changed schemas/ to kn-protocol first)
  - an insta snapshot:          cargo insta review (or INSTA_UPDATE=always), then read the diff
  - field_access::scans::*:     add the new owner or read to crates/core-authz/src/field_access/scans.rs
EOF
}

# Cargo's options for the test programs that hold fast tests, one word a line. nextest itself says
# which: it reads the profile's filter against every test program of the workspace, each with a
# stand-in that lists no tests, so nothing is built. A program that joins the filter is built
# without a change here; a kind this cannot name to Cargo is an error, never a skip.
fast_test_programs() {
  local dir=$1
  cargo metadata --format-version 1 --locked > "$dir/cargo.json" || return 1
  jq '.workspace_members as $members
    | [.packages[] | select(.id | IN($members[])) | . as $package | .targets[] | select(.test)
      | (.kind[0] | if IN("rlib", "dylib", "cdylib", "staticlib") then "lib" else . end) as $kind
      | (if $kind == "lib" then $package.name
         elif $kind == "test" then "\($package.name)::\(.name)"
         else "\($package.name)::\($kind)/\(.name)" end) as $id
      | {key: $id, value: {"binary-id": $id, "binary-name": .name, "package-id": $package.id,
          kind: $kind, "binary-path": "/usr/bin/true", "build-platform": "target"}}]
    | {"rust-binaries": from_entries,
       "rust-build-meta": {"target-directory": "", "base-output-directories": [],
         "non-test-binaries": {}, "build-script-out-dirs": {}, "linked-paths": [],
         platforms: null, "target-platforms": [], "target-platform": null}}' \
    "$dir/cargo.json" > "$dir/programs.json" || return 1
  cargo nextest list --cargo-metadata "$dir/cargo.json" --binaries-metadata "$dir/programs.json" \
    --profile fast --message-format json > "$dir/fast.json" 2> "$dir/list.log" \
    || { cat "$dir/list.log" >&2; return 1; }
  jq -r '[."rust-suites"[] | select(.status != "skipped-default-filter")
      | if .kind == "lib" or .kind == "proc-macro" then ["--lib"]
        elif .kind == "test" then ["--test", ."binary-name"]
        elif .kind == "bin" then ["--bin", ."binary-name"]
        else error("\(."binary-id"): a \(.kind) in the fast filter, unknown to precheck.sh") end]
    | if . == [] then error("the fast filter matches no test program") else unique[][] end' \
    "$dir/fast.json"
}

step "Format"
cargo fmt --all --check || failed+=("fmt: run cargo fmt --all")

step "No self-registration (spec p1/01, C5)"
if git ls-files -- '*.rs' '*Cargo.toml' \
  | xargs grep -nE '#\[ctor|linkme|inventory::submit!|distributed_slice'; then
  failed+=("self-registration: wire services explicitly in main()")
fi

step "Tenant SQL stays in kn-db (spec p1/02, C6)"
if git ls-files -- '*.rs' \
  | xargs grep -HniE 'AssertSqlSafe|set_config|app\.current_tenant_id|app\.current_org_node|set[[:space:]]+(local[[:space:]]+)?role'; then
  failed+=("sql guard: use kn_db's TenantTx/PlatformTx")
fi

step "Clippy"
cargo clippy --workspace --all-targets --locked -j "$jobs" -- -D warnings || failed+=("clippy")

step "Fast tests (nextest profile fast)"
# `--workspace` keeps Cargo's features, and so the build cache, those of a full run. Clippy above
# has type-checked the test programs this step leaves out.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
programs=()
if fast_test_programs "$work" > "$work/args"; then
  while IFS= read -r word; do programs+=("$word"); done < "$work/args"
  printf 'building: %s\n' "${programs[*]}"
  if ! cargo nextest run --workspace "${programs[@]}" --locked --no-tests=fail --profile fast --build-jobs "$jobs"; then
    hint
    failed+=("fast tests")
  fi
else
  failed+=("fast tests: could not tell which test programs hold them")
fi

if [ "${#failed[@]}" -gt 0 ]; then
  printf '\nprecheck failed:\n' >&2
  printf '  - %s\n' "${failed[@]}" >&2
  exit 1
fi
printf '\nprecheck passed.\n'
