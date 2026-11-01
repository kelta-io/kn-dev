#!/usr/bin/env bash
# P1.03 — system definition rows and the core metadata package install, per tenant (spec:
# kn-dev/specs/p1/03-kernel-metadata.md, Loader contract, R2, R21, R22, C1, C4, C5, C20, C30).
#
# Draft for kn-acceptance `kn/platform/` (Kelta Next suite), Kelta Next only. Status: not yet
# run; it can run as soon as `kn-core migrate` has the `load-core-metadata-package` step
# (README.md in this folder's parent).
#
# SQL probes as a superuser, like the P1.02 probes (it sources their lib.sh): definition rows,
# provenance and install state have no HTTP surface that shows ids, field order, stored
# constraints and provenance together. There is no system tenant (C26): every check runs over
# every tenant that is not DECOMMISSIONED, each against its own rows.
#
# With MIGRATE_CMD set, the script plants a fixture tenant with no content (superuser, random
# id, removed on exit), runs migrate, which must install the core package into it, checks the
# rows of every tenant, then runs migrate again, which must change nothing. Without it, only
# the row cases run, on the tenants the stack has.
#
# Cases:
#   the migrate report names each tenant                                   C30
#   each tenant has one active definition row per served system collection R21
#   audit field rows come first                                            R2
#   field rows follow the projection                                       R21
#   indexed means unique or reference                                      R21
#   constraints keys are the known six                                     R21
#   system field types are catalog keys                                    C5
#   kernel and package rows exist after migrate                            C1
#   core records have provenance rows                                      C20
#   a second migrate keeps every id                                        R22
#   a second migrate writes nothing                                        C4
#   a second migrate reports nothing                                       C30
#
# The migrate report (spec Loader contract → Report format) is migrate's stdout, one JSON
# object per line: `"kind": "item"` lines, then one `"kind": "summary"` line. Logs go to
# stderr. A stdout line that is anything else fails the migrate case it belongs to. What the
# second migrate reads (only `package_install`) is kn-core's
# `core_model::loader::tests::second_run_reads_only_package_install`, not this script's.
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   MIGRATE_CMD           optional. Runs one migrate to completion (`kn-migrate`, P1.02
#                         README). The migrate cases skip without it.
#   MIGRATE_TIMEOUT       optional. Seconds per migrate run (default 300).
#   TENANT_STATUS         optional. The fixture tenant's status (default ACTIVE).
#   TENANT_EDITION        optional. The fixture tenant's edition when there is no `tier` table
#                         to take one from (default "acc").
#   PACKAGE_COLLECTIONS   optional. Comma-separated <collection>:<table> pairs the core package
#                         must define besides the kernel. A pair counts once its table exists:
#                         each core-package file ships with the migration of its slice (Q2).
#                         Default "migration-runs:migration_run,migration-steps:migration_step"
#                         (slice 07).
#   CORE_PROFILES         optional. Comma-separated names of the core package's profiles
#                         (Q2). Default: the seven profiles today gives every new tenant.
#
# Column names: the spec's Tables → Column names (R21's definition rows, `package_install`,
# `package_state`). The script checks up front that the columns it reads exist and stops with
# one FAIL naming those that do not.
# shellcheck disable=SC2317  # cleanup helpers run indirectly, through on_exit
set -euo pipefail
shopt -s inherit_errexit
export TENANT_STATUS="${TENANT_STATUS:-ACTIVE}"
# In kn-acceptance this sits next to P1.02's lib.sh in kn/platform/.
# shellcheck source-path=SCRIPTDIR source=../../../p1-02/lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/../../../p1-02/lib.sh}"
MIGRATE_CMD="${MIGRATE_CMD:-}"
MIGRATE_TIMEOUT="${MIGRATE_TIMEOUT:-300}"
PACKAGE_COLLECTIONS="${PACKAGE_COLLECTIONS:-migration-runs:migration_run,migration-steps:migration_step}"
CORE_PROFILES="${CORE_PROFILES:-System Administrator,Standard User,Read Only,Marketing User,Contract Manager,Solution Manager,Minimum Access}"
WORK="$(mktemp -d)"
remove_work() { rm -rf "$WORK"; }
on_exit remove_work

KERNEL="tenants,users,profiles,collections,fields,field-types"
BASIC_TYPES="STRING,TEXT,INTEGER,LONG,DOUBLE,BOOLEAN,DATE,DATETIME,JSON,LOOKUP,MASTER_DETAIL"
AUDIT_ORDER="createdAt,createdBy,updatedAt,updatedBy"
KERNEL_SQL="ARRAY[$(sql_list "$KERNEL")]::text[]"
BASIC_SQL="ARRAY[$(sql_list "$BASIC_TYPES")]::text[]"
PROFILES_SQL="ARRAY[$(sql_list "$CORE_PROFILES")]::text[]"
# Tenants the loader installs into (Loader contract: every tenant not DECOMMISSIONED).
LIVE="status IS DISTINCT FROM 'DECOMMISSIONED'"
# Field rows of system collections, joined to their collection in the same tenant.
SYS_FIELDS="field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id
            JOIN tenant t ON t.id = c.tenant_id AND t.$LIVE
            WHERE c.system_collection AND c.active AND f.active"

echo "== package-rows"
require_stack

# --- precondition: the tables and columns this probe reads ---------------------------------
want_columns() { # <table> <column,...>: VALUES rows for the check below; no columns = the table only
  local table="$1" col out=""
  if [[ -z "${2:-}" ]]; then
    printf "(%s, NULL)" "$(sql_lit "$table")"
    return
  fi
  for col in ${2//,/ }; do out+="${out:+, }($(sql_lit "$table"), $(sql_lit "$col"))"; done
  printf '%s' "$out"
}
wanted="$(want_columns collection tenant_id,id,name,display_name,path,active,current_version,system_collection,updated_at),
$(want_columns field tenant_id,id,collection_id,name,type,field_order,display_name,description,unique_constraint,indexed,constraints,reference_target,track_history,active,updated_at),
$(want_columns field_type tenant_id,id,key,active,updated_at),
$(want_columns profile tenant_id,id,name,updated_at),
$(want_columns package_resource tenant_id,package_id,resource_type,natural_key,resource_id,ownership,content_hash,package_version),
$(want_columns record_version tenant_id),
$(want_columns package_install id,tenant_id,package_key,version,package_hash,installed_at),
$(want_columns package_state id,package_key,version,package_hash,installed_at),
$(want_columns package_platform_resource)"
absent_columns="$(admin_sql "
  WITH want(tbl, col) AS (VALUES $wanted)
  SELECT coalesce(string_agg(tbl || coalesce('.' || col, ''), ', ' ORDER BY tbl, col), '')
  FROM want
  WHERE CASE WHEN col IS NULL THEN to_regclass('public.' || tbl) IS NULL
             ELSE NOT EXISTS (SELECT 1 FROM pg_attribute a
                              WHERE a.attrelid = to_regclass('public.' || tbl)
                                AND a.attname = col AND a.attnum > 0 AND NOT a.attisdropped) END")"
if [[ -n "$absent_columns" ]]; then
  fail "slice 03 schema precondition" "missing tables or columns: $absent_columns (fix the probe if kn names them otherwise)"
  finish
fi

# --- helpers --------------------------------------------------------------------------------

# no_rows <case> <sql> [pass detail]: PASS when the query returns no row, else FAIL with the
# rows. A query error is that case's FAIL.
no_rows() {
  local out=""
  try out admin_sql "$2"
  if ((TRY_RC != 0)); then
    fail "$1" "query failed: $(one_line "$out")"
  elif [[ -z "$out" ]]; then
    pass "$1" "${3:-}"
  else
    fail "$1" "$(one_line "$out")"
  fi
}

# run_migrate <run>: runs MIGRATE_CMD once, its stdout (the report) to $WORK/<run>.out and its
# stderr (the logs) to $WORK/<run>.err; prints its exit code (124 = timed out).
run_migrate() {
  local rc=0
  timeout "$MIGRATE_TIMEOUT" bash -c "$MIGRATE_CMD" >"$WORK/$1.out" 2>"$WORK/$1.err" || rc=$?
  echo "$rc"
}

# report_problems <stdout>: what breaks the report format, one problem per line. Nothing when
# every non-empty line is a JSON object of kind "item" or "summary", there is exactly one
# summary, it is the last line, and its `actions` counts equal the item lines per action.
report_problems() {
  jq -R -s -r '
    [split("\n")[] | select(. != "")] as $lines
    | [$lines[] | (fromjson? // null)] as $objs
    | [$objs[] | select(type == "object" and .kind == "item")] as $items
    | [$objs[] | select(type == "object" and .kind == "summary")] as $summaries
    | ([range(0; $lines | length) as $i
        | $objs[$i] as $o
        | select(if ($o | type) != "object" then true else ($o.kind != "item" and $o.kind != "summary") end)
        | "stdout line \($i + 1) is not a report line: \($lines[$i][0:80])"]
       + if ($summaries | length) != 1 then ["\($summaries | length) summary lines, want 1"]
         elif ($objs[-1] | if type == "object" then .kind else null end) != "summary" then ["the summary is not the last line"]
         else ($items | group_by(.action) | map({key: (.[0].action | tostring), value: length}) | from_entries) as $n
           | ($summaries[0].actions | if type == "object" then . else {} end) as $s
           | [([$n, $s] | map(keys) | add | unique)[]
              | select(($n[.] // 0) != ($s[.] // 0))
              | "summary counts \(.) \($s[.] // 0), item lines \($n[.] // 0)"]
         end)[]' "$1"
}

# report_items <stdout>: the item lines, compact, one per line.
report_items() { jq -R -c 'fromjson? | select(type == "object" and .kind == "item")' <"$1"; }

# report_summary <stdout>: the last summary line, compact; `{}` when there is none.
report_summary() {
  local summary
  summary="$(jq -R -c 'fromjson? | select(type == "object" and .kind == "summary")' <"$1" | tail -n 1)"
  printf '%s' "${summary:-"{}"}"
}

# plant_bare_tenant <var>: a tenant row with no package content, as the superuser, removed on
# exit by lib.sh. It fills the columns spec 03 adds to `tenant` (name, edition) when present.
plant_bare_tenant() {
  local id edition=""
  id="$(new_uuid_v7)"
  FIXTURE_TENANTS+=("$id")
  if [[ -n "$(admin_sql "SELECT 1 WHERE to_regclass('public.tier') IS NOT NULL")" ]]; then
    edition="$(admin_sql "SELECT code FROM public.tier ORDER BY code LIMIT 1")"
  fi
  insert_known public.tenant "id='$id'" "slug='acc-$(rand_hex 5)'" "data_schema='t_${id//-/}'" \
    "status=$(sql_lit "$TENANT_STATUS")" "name='Acceptance fixture'" \
    "edition=$(sql_lit "${edition:-${TENANT_EDITION:-acc}}")" "created_at=now()" "updated_at=now()"
  printf -v "$1" '%s' "$id"
}

# The system collections every tenant must have: the kernel, plus each PACKAGE_COLLECTIONS
# pair whose table exists.
EXPECTED="$KERNEL"
NOT_YET=""
IFS=',' read -r -a _pairs <<<"$PACKAGE_COLLECTIONS"
for pair in "${_pairs[@]}"; do
  [[ -n "$pair" ]] || continue
  if [[ -n "$(admin_sql "SELECT 1 WHERE to_regclass($(sql_lit "public.${pair#*:}")) IS NOT NULL")" ]]; then
    EXPECTED+=",${pair%%:*}"
  else
    NOT_YET+="${NOT_YET:+, }${pair%%:*} (no table ${pair#*:} yet)"
  fi
done
EXPECTED_SQL="ARRAY[$(sql_list "$EXPECTED")]::text[]"

# --- first migrate: install into a bare tenant ----------------------------------------------
FIXTURE=""
if [[ -z "$MIGRATE_CMD" ]]; then
  skip "the migrate report names each tenant" "needs MIGRATE_CMD"
else
  plant_bare_tenant FIXTURE
  name="the migrate report names each tenant"
  rc="$(run_migrate migrate-1)"
  problems="$(report_problems "$WORK/migrate-1.out")"
  report_items "$WORK/migrate-1.out" >"$WORK/items-1.jsonl" || true
  summary="$(report_summary "$WORK/migrate-1.out")"
  items="$(wc -l <"$WORK/items-1.jsonl")"
  failed="$(jq -r 'select(.action == "FAILED") | "\(.tenant // .resource // "-") \(.collection // "-") \(.naturalKey // "-")"' "$WORK/items-1.jsonl")"
  fixture_actions="$(jq -r --arg t "$FIXTURE" 'select(.tenant == $t) | .action' "$WORK/items-1.jsonl" | sort | uniq -c | tr -s ' \n' ' ')"
  fixture_records="$(jq -r --arg t "$FIXTURE" 'select(.tenant == $t and .action == "CREATE") | .collection' "$WORK/items-1.jsonl" | sort -u | tr '\n' ' ')"
  named="$(jq -r 'select(has("tenant")) | .tenant' "$WORK/items-1.jsonl" | sort -u)"
  installed="$(jq -r '.tenants.installed // 0' <<<"$summary")"
  tenants_failed="$(jq -r '.tenants.failed // 0' <<<"$summary")"
  unknown=""
  if [[ -n "$named" ]]; then
    unknown="$(admin_sql "SELECT coalesce(string_agg(n, ' '), '') FROM unnest(ARRAY[$(sql_list "${named//$'\n'/,}")]) AS n
                          WHERE NOT EXISTS (SELECT 1 FROM tenant t WHERE t.id::text = n)")"
  fi
  # C30: the install is recorded, with the hash `package_state` holds for every tenant.
  recorded="$(admin_sql "SELECT count(*) FROM package_install i
                         JOIN package_state s ON s.package_key = i.package_key AND s.package_hash = i.package_hash
                         WHERE i.tenant_id::text = $(sql_lit "$FIXTURE") AND i.package_key = 'core'")"
  if [[ "$rc" != 0 ]]; then
    fail "$name" "migrate exited $rc: $(tail -n 3 "$WORK/migrate-1.err" | tr '\n' '|')"
  elif [[ -n "$problems" ]]; then
    fail "$name" "report format: $(one_line "$problems")"
  elif ((items == 0)); then
    fail "$name" "no item line in the report"
  elif [[ -n "$failed" ]]; then
    fail "$name" "FAILED items: $(one_line "$failed")"
  elif [[ -z "$fixture_actions" ]]; then
    fail "$name" "no line names the bare tenant $FIXTURE"
  elif [[ "$fixture_actions" != *" CREATE "* || "$(wc -w <<<"$fixture_actions")" != 2 ]]; then
    fail "$name" "the bare tenant's items are not all CREATE: $fixture_actions"
  elif [[ " $fixture_records" != *" field-types "* || " $fixture_records" != *" profiles "* ]]; then
    fail "$name" "the bare tenant's items lack field-types or profiles records: $fixture_records"
  elif [[ -n "$unknown" ]]; then
    fail "$name" "lines name tenants that do not exist: $unknown"
  elif ((installed < 1 || tenants_failed != 0)); then
    fail "$name" "summary tenants: $(jq -c '.tenants' <<<"$summary")"
  elif [[ "$recorded" != 1 ]]; then
    fail "$name" "the bare tenant has no package_install row for core with package_state's hash"
  else
    pass "$name" "$items items; tenants named: $(wc -l <<<"$named"); summary tenants: $(jq -c '.tenants' <<<"$summary")"
  fi
fi

TENANTS="$(admin_sql "SELECT count(*) FROM tenant WHERE $LIVE")"
if [[ -n "$FIXTURE" ]]; then
  PROFILES_DETAIL="profiles checked on the bare tenant"
else
  PROFILES_DETAIL="profiles not checked: needs MIGRATE_CMD"
fi
if [[ "$TENANTS" == 0 ]]; then
  for name in "each tenant has one active definition row per served system collection" \
              "audit field rows come first" "field rows follow the projection" \
              "indexed means unique or reference" "constraints keys are the known six" \
              "system field types are catalog keys" "kernel and package rows exist after migrate" \
              "core records have provenance rows"; do
    skip "$name" "no tenant to check (set MIGRATE_CMD to plant one)"
  done
else
  # --- R21: one active definition row per expected collection, per tenant
  no_rows "each tenant has one active definition row per served system collection" "
    SELECT t.id || ' ' || n FROM tenant t CROSS JOIN unnest($EXPECTED_SQL) AS n
    WHERE t.$LIVE
      AND (SELECT count(*) FROM collection c
           WHERE c.tenant_id = t.id AND c.name = n AND c.system_collection AND c.active
             AND c.path = '/api/' || n AND c.current_version = 1 AND c.display_name IS NOT NULL) <> 1
    ORDER BY 1 LIMIT 20" "$TENANTS tenants${NOT_YET:+; not yet: $NOT_YET}"

  # --- R2: the four audit fields come first, in this order
  no_rows "audit field rows come first" "
    SELECT c.tenant_id || ' ' || c.name FROM collection c JOIN tenant t ON t.id = c.tenant_id AND t.$LIVE
    WHERE c.system_collection AND c.active
      AND (SELECT string_agg(f.name, ',' ORDER BY f.field_order)
           FROM (SELECT name, field_order FROM field
                 WHERE tenant_id = c.tenant_id AND collection_id = c.id AND active
                 ORDER BY field_order LIMIT 4) f) IS DISTINCT FROM $(sql_lit "$AUDIT_ORDER")
    ORDER BY 1 LIMIT 20"

  # --- R21: the projection of each field
  no_rows "field rows follow the projection" "
    SELECT c.tenant_id || ' ' || c.name || '.' || f.name FROM $SYS_FIELDS
      AND (f.track_history IS DISTINCT FROM false
           OR (c.name = ANY ($KERNEL_SQL) AND f.display_name IS DISTINCT FROM f.name)
           OR (f.name IN ('createdBy', 'updatedBy') AND f.reference_target IS DISTINCT FROM 'users'))
    ORDER BY 1 LIMIT 10"

  no_rows "indexed means unique or reference" "
    SELECT c.tenant_id || ' ' || c.name || '.' || f.name FROM $SYS_FIELDS
      AND f.indexed IS DISTINCT FROM (coalesce(f.unique_constraint, false) OR f.reference_target IS NOT NULL)
    ORDER BY 1 LIMIT 10"

  no_rows "constraints keys are the known six" "
    SELECT DISTINCT k
    FROM (SELECT f.constraints::jsonb AS j FROM $SYS_FIELDS
            AND f.constraints IS NOT NULL AND jsonb_typeof(f.constraints::jsonb) = 'object') s,
         LATERAL jsonb_object_keys(s.j) AS k
    WHERE k NOT IN ('minLength', 'maxLength', 'pattern', 'minValue', 'maxValue', 'enumValues')"

  # --- C5: a system field row stores its catalog key (the tenant's own entry) and its description
  no_rows "system field types are catalog keys" "
    SELECT c.tenant_id || ' ' || c.name || '.' || f.name || ' ' || coalesce(f.type, 'NULL') FROM $SYS_FIELDS
      AND (NOT EXISTS (SELECT 1 FROM field_type ft
                       WHERE ft.tenant_id = f.tenant_id AND ft.key = f.type AND ft.active)
           OR (f.name = 'createdAt' AND f.description IS DISTINCT FROM 'When the record was created.')
           OR (f.name = 'createdBy' AND f.description IS DISTINCT FROM 'User who created the record.')
           OR (f.name = 'updatedAt' AND f.description IS DISTINCT FROM 'When the record was last modified.')
           OR (f.name = 'updatedBy' AND f.description IS DISTINCT FROM 'User who last modified the record.'))
    ORDER BY 1 LIMIT 10"

  # --- C1: the package records are there: the basic field types in every tenant (read-only in
  # Phase 1, Q5), and the core profiles in the bare tenant (a tenant may delete or rename its
  # own, which the install keeps, C20).
  no_rows "kernel and package rows exist after migrate" "
    SELECT t.id || ' field-types:' || k FROM tenant t CROSS JOIN unnest($BASIC_SQL) AS k
    WHERE t.$LIVE
      AND NOT EXISTS (SELECT 1 FROM field_type ft WHERE ft.tenant_id = t.id AND ft.key = k AND ft.active)
    UNION ALL
    SELECT t.id || ' profiles:' || p FROM tenant t CROSS JOIN unnest($PROFILES_SQL) AS p
    WHERE t.id::text = $(sql_lit "$FIXTURE")
      AND NOT EXISTS (SELECT 1 FROM profile pr WHERE pr.tenant_id = t.id AND pr.name = p)
    ORDER BY 1 LIMIT 20" "$PROFILES_DETAIL"

  # --- C20: every core record has its provenance row. Field types: every tenant, CREATED (the
  # converter imports none, Tables). The bare tenant: every field type and profile, CREATED.
  provenance_gap() { # <table> <collection> <natural key column> <tenant filter>
    printf "SELECT r.tenant_id || ' %s:' || r.%s FROM %s r JOIN tenant t ON t.id = r.tenant_id AND t.%s
            WHERE %s AND NOT EXISTS (
              SELECT 1 FROM package_resource p
              WHERE p.tenant_id = r.tenant_id AND p.package_id = 'core' AND p.resource_type = '%s'
                AND p.natural_key = r.%s AND p.resource_id = r.id AND p.ownership = 'CREATED'
                AND coalesce(p.content_hash, '') <> '' AND p.package_version IS NOT NULL)" \
      "$2" "$3" "$1" "$LIVE" "$4" "$2" "$3"
  }
  no_rows "core records have provenance rows" "
    $(provenance_gap field_type field-types key "r.key = ANY ($BASIC_SQL)")
    UNION ALL
    $(provenance_gap profile profiles name "r.tenant_id::text = $(sql_lit "$FIXTURE")")
    ORDER BY 1 LIMIT 20" "$PROFILES_DETAIL"
fi

# --- second migrate: keeps every id, writes nothing, reports nothing ------------------------

# Every definition row and field type, with its id.
ids_snapshot() {
  admin_sql "SELECT 'c ' || c.tenant_id || ' ' || c.name || '=' || c.id FROM collection c WHERE c.system_collection
             UNION ALL
             SELECT 'f ' || f.tenant_id || ' ' || c.name || '.' || f.name || '=' || f.id
             FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id
             WHERE c.system_collection
             UNION ALL
             SELECT 't ' || ft.tenant_id || ' ' || ft.key || '=' || ft.id FROM field_type ft
             ORDER BY 1"
}

# What a write would move: version rows, the outbox identity sequences (relayed rows are
# deleted, so a row count would miss a write), the newest updated_at of each content table,
# and a digest of each install-state and provenance table.
writes_snapshot() {
  local parts=("SELECT 'record_version ' || count(*) FROM record_version") t
  for t in outbox platform_outbox; do
    if [[ -n "$(admin_sql "SELECT 1 WHERE to_regclass('public.$t') IS NOT NULL")" ]]; then
      parts+=("SELECT '$t seq ' || coalesce(pg_sequence_last_value(pg_get_serial_sequence('public.$t', 'seq'))::text, '-')")
    fi
  done
  for t in collection field field_type profile; do
    parts+=("SELECT '$t updated ' || coalesce(max(updated_at)::text, '-') FROM $t")
  done
  # The install state, by the spec's column names (Tables).
  parts+=("SELECT 'package_install ' || count(*) || ' ' || md5(coalesce(string_agg(concat_ws('|', id, tenant_id, package_key, version, package_hash, installed_at), ',' ORDER BY tenant_id, package_key), '')) FROM package_install")
  parts+=("SELECT 'package_state ' || count(*) || ' ' || md5(coalesce(string_agg(concat_ws('|', id, package_key, version, package_hash, installed_at), ',' ORDER BY package_key), '')) FROM package_state")
  for t in package_platform_resource package_resource; do
    parts+=("SELECT '$t ' || count(*) || ' ' || md5(coalesce(string_agg(x::text, ',' ORDER BY x::text), '')) FROM $t x")
  done
  local IFS=$'\n'
  admin_sql "SELECT x FROM ($(sed 's/$/ UNION ALL/; $ s/ UNION ALL$//' <<<"${parts[*]}")) s(x) ORDER BY x"
}

if [[ -z "$MIGRATE_CMD" ]]; then
  skip "a second migrate keeps every id" "needs MIGRATE_CMD"
  skip "a second migrate writes nothing" "needs MIGRATE_CMD"
  skip "a second migrate reports nothing" "needs MIGRATE_CMD"
else
  ids_before="$(ids_snapshot)"
  writes_before="$(writes_snapshot)"
  rc="$(run_migrate migrate-2)"
  ids_after="$(ids_snapshot)"
  writes_after="$(writes_snapshot)"

  if [[ "$rc" != 0 ]]; then
    for name in "a second migrate keeps every id" "a second migrate writes nothing" \
                "a second migrate reports nothing"; do
      fail "$name" "second migrate exited $rc: $(tail -n 3 "$WORK/migrate-2.err" | tr '\n' '|')"
    done
  else
    name="a second migrate keeps every id"
    gone="$(comm -23 <(sort <<<"$ids_before") <(sort <<<"$ids_after"))"
    if [[ -z "$gone" ]]; then
      pass "$name" "$(wc -l <<<"$ids_before") rows"
    else
      fail "$name" "changed or removed: $(head -5 <<<"$gone" | tr '\n' ' ')"
    fi

    name="a second migrate writes nothing"
    if [[ "$writes_after" == "$writes_before" ]]; then
      pass "$name"
    else
      fail "$name" "moved: $(one_line "$(diff <(echo "$writes_before") <(echo "$writes_after") | grep '^[<>]' || true)")"
    fi

    # An empty item list, and a summary of zeros: every action count, and the installed and
    # failed tenant counts. Every tenant not DECOMMISSIONED is skipped as current.
    name="a second migrate reports nothing"
    problems="$(report_problems "$WORK/migrate-2.out")"
    report_items "$WORK/migrate-2.out" >"$WORK/items-2.jsonl" || true
    summary="$(report_summary "$WORK/migrate-2.out")"
    nonzero="$(jq -r '[(.actions // {} | to_entries[] | select(.value != 0) | "\(.key) \(.value)"),
                       (.tenants // {} | to_entries[] | select(.key != "skipped" and .value != 0)
                        | "tenants.\(.key) \(.value)")] | join(", ")' <<<"$summary")"
    skipped="$(jq -r '.tenants.skipped // 0' <<<"$summary")"
    live="$(admin_sql "SELECT count(*) FROM tenant WHERE $LIVE")"
    if [[ -n "$problems" ]]; then
      fail "$name" "report format: $(one_line "$problems")"
    elif [[ -s "$WORK/items-2.jsonl" ]]; then
      fail "$name" "item lines: $(one_line "$(head -n 5 "$WORK/items-2.jsonl")")"
    elif [[ -n "$nonzero" ]]; then
      fail "$name" "summary counts other than zero: $nonzero"
    elif [[ "$skipped" != "$live" ]]; then
      fail "$name" "summary skips $skipped tenants; $live are not DECOMMISSIONED"
    else
      pass "$name" "no item line; $skipped tenants skipped"
    fi
  fi
fi

finish
