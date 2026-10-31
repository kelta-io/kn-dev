#!/usr/bin/env bash
# P1.03 — system definition rows and the metadata loader (spec: kn-dev/specs/p1/03-kernel-metadata.md).
#
# Draft for kn-acceptance `platform/`. Status: not yet run. See README.md in this folder.
# Covers R2, R21, R22, R33 (should pass on both stacks) and C1, C4, C5, C20 (new-stack only).
#
# SQL probes as a superuser, like the P1.02 probes: the definition rows have no HTTP surface
# that shows ids, order and stored constraints together. Writes nothing itself; the two
# migrate cases run MIGRATE_CMD, which must be safe to repeat (spec 02 R20).
#
# Environment:
#   PGHOST, PGPORT (default 5432), PGDATABASE   the stack's control-plane database
#   ADMIN_USER, ADMIN_PASSWORD                  a superuser (reads only)
#   STACK                 "today" (default) or "kn"
#   MIGRATE_CMD           optional. Runs one migrate to completion (P1.02 README shows the
#                         command per stack). The migrate cases skip without it.
#   SYSTEM_COLLECTIONS    optional. Comma-separated names whose rows must exist. Default: the
#                         kernel plus migration-runs and migration-steps (spec Q2), which both
#                         stacks have.
#   OUTBOX_TABLE          optional. Slice 05's outbox table on kn (default "outbox").
#   PSQL_TIMEOUT          optional. Seconds per psql call (default 30).
#
# Needs bash 4.4+, psql 15+. Prints one PASS, FAIL or SKIP line per case. Exits non-zero only
# on FAIL.
set -uo pipefail

: "${PGHOST:?set PGHOST}" "${PGDATABASE:?set PGDATABASE}"
: "${ADMIN_USER:?set ADMIN_USER}" "${ADMIN_PASSWORD:?set ADMIN_PASSWORD}"
export PGHOST PGDATABASE PGPORT="${PGPORT:-5432}"
STACK="${STACK:-today}"
PSQL_TIMEOUT="${PSQL_TIMEOUT:-30}"
OUTBOX_TABLE="${OUTBOX_TABLE:-outbox}"
SYSTEM_TENANT="00000000-0000-0000-0000-000000000001"
FAILURES=0

pass() { printf 'PASS   %s\n' "$1"; }
fail() { printf 'FAIL   %s: %s\n' "$1" "$2"; FAILURES=$((FAILURES + 1)); }
skip() { printf 'SKIP   %s: %s\n' "$1" "$2"; }

sql() { PGUSER="$ADMIN_USER" PGPASSWORD="$ADMIN_PASSWORD" timeout "$PSQL_TIMEOUT" \
        psql -X -q -A -t -v ON_ERROR_STOP=1 -c "$1"; }

IFS=',' read -r -a NAMES <<< "${SYSTEM_COLLECTIONS:-tenants,users,profiles,collections,fields,migration-runs,migration-steps}"
[[ "$STACK" == kn && -z "${SYSTEM_COLLECTIONS:-}" ]] && NAMES+=(field-types)
NAME_LIST="$(printf "'%s'," "${NAMES[@]}")"; NAME_LIST="${NAME_LIST%,}"
SYS_FIELDS="field f JOIN collection c ON c.id = f.collection_id
            WHERE c.system_collection AND c.tenant_id = '$SYSTEM_TENANT' AND f.active"

# R21, R33 — one active definition row per system collection, owned by the system tenant.
case_name="one active definition row per served system collection"
bad="$(sql "SELECT n FROM unnest(ARRAY[$NAME_LIST]) AS n
            WHERE (SELECT count(*) FROM collection c
                   WHERE c.name = n AND c.system_collection AND c.active
                     AND c.tenant_id = '$SYSTEM_TENANT' AND c.path = '/api/' || n
                     AND c.current_version = 1) <> 1")"
[[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "missing or duplicated: $(tr '\n' ' ' <<<"$bad")"

case_name="definition rows belong to the system tenant"
bad="$(sql "SELECT c.name FROM collection c WHERE c.system_collection AND c.tenant_id <> '$SYSTEM_TENANT'
            UNION ALL
            SELECT c.name || '.' || f.name FROM field f JOIN collection c ON c.id = f.collection_id
            WHERE c.system_collection AND f.tenant_id IS DISTINCT FROM '$SYSTEM_TENANT'")"
[[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "$(head -5 <<<"$bad" | tr '\n' ' ')"

# R2 — the four audit fields come first, in this order.
case_name="audit field rows come first"
bad="$(sql "SELECT c.name FROM collection c
            WHERE c.name = ANY(ARRAY[$NAME_LIST]) AND c.system_collection
              AND (SELECT string_agg(f.name, ',' ORDER BY f.field_order)
                   FROM (SELECT * FROM field WHERE collection_id = c.id AND active
                         ORDER BY field_order LIMIT 4) f)
                  IS DISTINCT FROM 'createdAt,createdBy,updatedAt,updatedBy'")"
[[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "$(tr '\n' ' ' <<<"$bad")"

# R21 — field rows follow the projection.
case_name="field rows follow the projection"
bad="$(sql "SELECT c.name || '.' || f.name FROM $SYS_FIELDS
              AND (f.track_history IS DISTINCT FROM false
                   OR (c.name = ANY(ARRAY['tenants','users','profiles','collections','fields'])
                       AND f.display_name IS DISTINCT FROM f.name)
                   OR (f.name IN ('createdBy','updatedBy') AND f.reference_target IS DISTINCT FROM 'users'))
            LIMIT 10")"
[[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "$(tr '\n' ' ' <<<"$bad")"

case_name="indexed means unique or reference"
bad="$(sql "SELECT c.name || '.' || f.name FROM $SYS_FIELDS
              AND f.indexed IS DISTINCT FROM (coalesce(f.unique_constraint, false) OR f.reference_target IS NOT NULL)
            LIMIT 10")"
[[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "$(tr '\n' ' ' <<<"$bad")"

case_name="constraints keys are the known six"
bad="$(sql "SELECT DISTINCT k
            FROM (SELECT f.constraints::jsonb AS j FROM $SYS_FIELDS
                    AND f.constraints IS NOT NULL AND jsonb_typeof(f.constraints::jsonb) = 'object') s,
                 LATERAL jsonb_object_keys(s.j) AS k
            WHERE k NOT IN ('minLength','maxLength','pattern','minValue','maxValue','enumValues')")"
[[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "unexpected keys: $(tr '\n' ' ' <<<"$bad")"

# C5 — stored types are catalog keys on kn (today stores lossy lowercase names).
case_name="system field types are catalog keys"
if [[ "$STACK" != kn ]]; then
  skip "$case_name" "new-stack only (spec C5)"
else
  bad="$(sql "SELECT DISTINCT f.type FROM $SYS_FIELDS
                AND f.type NOT IN (SELECT key FROM field_type WHERE tenant_id = '$SYSTEM_TENANT')")"
  [[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "not catalog keys: $(tr '\n' ' ' <<<"$bad")"
fi

# C1 — the kernel and the Phase 1 package rows exist after migrate, field_type is seeded.
case_name="kernel and package rows exist after migrate"
if [[ "$STACK" != kn ]]; then
  skip "$case_name" "new-stack only (spec C1, C6)"
else
  missing="$(sql "SELECT k FROM unnest(ARRAY['STRING','TEXT','INTEGER','LONG','DOUBLE','BOOLEAN','DATE',
                    'DATETIME','JSON','LOOKUP','MASTER_DETAIL']) AS k
                  WHERE NOT EXISTS (SELECT 1 FROM field_type t WHERE t.key = k
                                    AND t.tenant_id = '$SYSTEM_TENANT' AND t.active)")"
  [[ -z "$missing" ]] && pass "$case_name" || fail "$case_name" "field_type lacks: $(tr '\n' ' ' <<<"$missing")"
fi

# C20 — every core-package record has a provenance row.
case_name="core records have provenance rows"
if [[ "$STACK" != kn ]]; then
  skip "$case_name" "new-stack only (spec C20)"
else
  bad="$(sql "SELECT t.key FROM field_type t WHERE t.tenant_id = '$SYSTEM_TENANT'
                AND NOT EXISTS (SELECT 1 FROM module_provisioned_resource p
                                WHERE p.module_id = 'core' AND p.resource_type = 'field-types'
                                  AND p.natural_key = t.key AND p.resource_id::text = t.id::text
                                  AND p.content_hash IS NOT NULL)")"
  [[ -z "$bad" ]] && pass "$case_name" || fail "$case_name" "no provenance: $(tr '\n' ' ' <<<"$bad")"
fi

# R22 and C4 — a second migrate keeps every id; on kn it also writes nothing.
snapshot() {
  sql "SELECT 'c:' || c.name || '=' || c.id FROM collection c WHERE c.system_collection
       UNION ALL
       SELECT 'f:' || c.name || '.' || f.name || '=' || f.id
       FROM field f JOIN collection c ON c.id = f.collection_id WHERE c.system_collection
       ORDER BY 1"
}
writes() {
  sql "SELECT (SELECT count(*) FROM record_version WHERE tenant_id = '$SYSTEM_TENANT') || '/' ||
              (SELECT count(*) FROM $OUTBOX_TABLE) || '/' ||
              (SELECT coalesce(max(updated_at)::text, '-') FROM collection WHERE system_collection) || '/' ||
              (SELECT coalesce(max(f.updated_at)::text, '-') FROM field f
                 JOIN collection c ON c.id = f.collection_id WHERE c.system_collection)"
}
if [[ -z "${MIGRATE_CMD:-}" ]]; then
  skip "a second migrate keeps every id" "needs MIGRATE_CMD"
  skip "a second migrate writes nothing" "needs MIGRATE_CMD"
else
  bash -c "$MIGRATE_CMD" >/dev/null 2>&1 || fail "a second migrate keeps every id" "first migrate failed"
  before="$(snapshot)"
  [[ "$STACK" == kn ]] && writes_before="$(writes)"
  if ! bash -c "$MIGRATE_CMD" >/dev/null 2>&1; then
    fail "a second migrate keeps every id" "second migrate failed"
  else
    after="$(snapshot)"
    gone="$(comm -23 <(sort <<<"$before") <(sort <<<"$after"))"
    [[ -z "$gone" ]] && pass "a second migrate keeps every id" \
      || fail "a second migrate keeps every id" "changed or removed: $(head -5 <<<"$gone" | tr '\n' ' ')"
    if [[ "$STACK" != kn ]]; then
      skip "a second migrate writes nothing" "new-stack only (spec C4)"
    elif [[ "$(writes)" == "$writes_before" ]]; then
      pass "a second migrate writes nothing"
    else
      fail "a second migrate writes nothing" "versions/outbox/updated_at moved: $writes_before -> $(writes)"
    fi
  fi
fi

exit $(( FAILURES == 0 ? 0 : 1 ))
