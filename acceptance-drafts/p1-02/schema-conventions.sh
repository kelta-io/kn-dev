#!/usr/bin/env bash
# P1.02 — the stack's database follows Kelta Next's schema conventions (spec:
# kn-dev/specs/p1/02-kn-db.md, R1; C10 and C12, which §6 covers through R1's catalog check).
#
# Draft for kn-acceptance `platform/` (Kelta Next suite), Kelta Next only. Status: not yet run
# on a Kelta Next stack (see README.md).
#
# kn_db::testing::check_catalog runs per repo, on that repo's own sqlx::test database. This probe
# runs the policy and id rules on the stack's database after every migrator the stack runs
# (kn-core's and, in the all-in-one binary, each module's), so it also sees what only the composed
# schema has. It reads the catalog only: no fixtures, no writes, no probe role.
#
# Tables are discovered from the catalog in SCHEMAS (default public) and classified by the spec's
# terms (lib.sh, KN_TABLES): `tenant` is self-scoped; a table with a tenant_id column is a tenant
# table; every other table is a platform table. Not checked: the sqlx history tables
# (_kn_migrations_<repo>, shaped by sqlx) and tables that belong to an extension.
#
# Cases:
#   tenant is self-scoped by one tenant_isolation policy that reads the pin     R1
#   every tenant table has RLS forced and one tenant_isolation policy
#     that reads the pin                                                        R1, C12
#   every platform table has RLS forced and no policy                           R1, C12
#   every id column is uuid with no default                                     C10
# "Reads the pin": the one policy is PERMISSIVE, FOR ALL, TO public, and both its USING and its
# WITH CHECK (USING when WITH CHECK is absent) compare the tenant column with
# COALESCE(kn_pinned_tenant(), the binding), as the policy contract writes it.
#
# Environment: lib.sh's connection variables. PROBE_PASSWORD is not needed.
set -euo pipefail
shopt -s inherit_errexit
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"

echo "== schema-conventions"
require_stack

# policy_violations <self|tenant|platform>: one line per table of that kind that breaks the
# policy form, "<table>: <problems>".
policy_violations() {
  local col="CASE k.kind WHEN 'self' THEN 'id' ELSE 'tenant_id' END"
  # reads_pin <expression column>: the expression compares the tenant column with the pin and
  # the binding.
  reads_pin() {
    printf "(%s ~ ('(^|[^a-z_])' || %s || ' = COALESCE\\(') AND %s LIKE '%%kn_pinned_tenant()%%' AND %s LIKE '%%app.current_tenant_id%%')" \
      "$1" "$col" "$1" "$1"
  }
  admin_sql "
    WITH k AS ($KN_TABLES),
    p AS (
      SELECT schemaname, tablename, policyname,
             policyname = 'tenant_isolation' AND cmd = 'ALL' AND permissive = 'PERMISSIVE'
               AND roles = '{public}'::name[] AS form_ok,
             coalesce(qual, '') AS using_expr,
             coalesce(with_check, qual, '') AS check_expr
      FROM pg_policies),
    t AS (
      SELECT k.name, k.kind, k.rls, k.forced, $col AS col,
             count(p.policyname) AS n,
             coalesce(string_agg(p.policyname::text, ',' ORDER BY p.policyname), 'none') AS names,
             bool_and(p.form_ok) AS form_ok,
             bool_and($(reads_pin p.using_expr) AND $(reads_pin p.check_expr)) AS reads_pin
      FROM k LEFT JOIN p ON p.schemaname = k.nspname AND p.tablename = k.relname
      WHERE k.kind = '$1'
      GROUP BY k.name, k.kind, k.rls, k.forced)
    SELECT name || ': ' || concat_ws('; ',
             CASE WHEN NOT (rls AND forced) THEN 'RLS not enabled and forced' END,
             CASE WHEN kind = 'platform' AND n > 0 THEN 'has policies ' || names END,
             CASE WHEN kind <> 'platform' AND n <> 1 THEN n || ' policies (' || names || ')' END,
             CASE WHEN kind <> 'platform' AND n = 1 AND NOT form_ok
                  THEN 'policy ' || names || ' is not tenant_isolation, PERMISSIVE, FOR ALL, TO public' END,
             CASE WHEN kind <> 'platform' AND n = 1 AND NOT reads_pin
                  THEN 'policy does not compare ' || col || ' with COALESCE(kn_pinned_tenant(), the binding) in USING and WITH CHECK' END)
    FROM t
    WHERE NOT (rls AND forced) OR (kind = 'platform' AND n > 0)
       OR (kind <> 'platform' AND (n <> 1 OR NOT form_ok OR NOT reads_pin))
    ORDER BY name"
}

count_kind() { admin_sql "SELECT count(*) FROM ($KN_TABLES) k WHERE kind = '$1'"; }

# --- R1: tenant is self-scoped
name="tenant is self-scoped by one tenant_isolation policy that reads the pin"
bad="$(policy_violations self)"
if [[ -z "$bad" ]]; then pass "$name"; else fail "$name" "$bad"; fi

# --- R1, C12: tenant tables
name="every tenant table has RLS forced and one tenant_isolation policy that reads the pin"
n="$(count_kind tenant)"
bad="$(policy_violations tenant)"
if [[ "$n" == "0" ]]; then
  skip "$name" "no tenant table besides tenant yet"
elif [[ -z "$bad" ]]; then
  pass "$name" "$n tables"
else
  fail "$name" "${bad//$'\n'/ | }"
fi

# --- R1, C12: platform tables
name="every platform table has RLS forced and no policy"
n="$(count_kind platform)"
bad="$(policy_violations platform)"
if [[ "$n" == "0" ]]; then
  skip "$name" "no platform table yet"
elif [[ -z "$bad" ]]; then
  pass "$name" "$n tables"
else
  fail "$name" "${bad//$'\n'/ | }"
fi

# --- C10: ids are uuid, generated by the application
# An id column: named id or *_id, or part of a primary or foreign key.
name="every id column is uuid with no default"
result="$(admin_sql "
  WITH k AS ($KN_TABLES),
  c AS (
    SELECT k.name || '.' || a.attname AS col, a.atttypid, a.atthasdef OR a.attidentity <> '' AS has_default,
           format_type(a.atttypid, a.atttypmod) AS type
    FROM k JOIN pg_attribute a ON a.attrelid = k.oid AND a.attnum > 0 AND NOT a.attisdropped
    WHERE a.attname = 'id' OR a.attname LIKE '%\_id'
       OR EXISTS (SELECT 1 FROM pg_constraint con WHERE con.conrelid = k.oid
                  AND con.contype IN ('p', 'f') AND a.attnum = ANY (con.conkey)))
  SELECT count(*)::text || '|' || coalesce(string_agg(
           col || ' ' || type || CASE WHEN has_default THEN ' with a default' ELSE '' END, ', ' ORDER BY col)
           FILTER (WHERE atttypid <> 'uuid'::regtype OR has_default), '')
  FROM c")"
checked="${result%%|*}"; bad="${result#*|}"
if [[ -z "$bad" ]]; then
  pass "$name" "$checked columns"
else
  fail "$name" "$bad"
fi

finish
