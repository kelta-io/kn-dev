#!/usr/bin/env bash
# P1.06 — tenant provisioning as the database sees it (spec:
# kn-dev/specs/p1/06-tenants-users-me.md, Tenant lifecycle contract, R3, R4, C1, C7, C8, C17,
# C26; reviewed 2026-11-01).
#
# Kelta Next only (spec §6). It needs the platform tenant API through the
# edge (slice 10) and a platform admin's token (slice 09a's bootstrap admin) on top of slice 06:
# with KN_SLICES set and without 06, 09a or 10, every case prints SKIP "runs when 06 / 09a / 10
# land". The Phase 1 gate (acceptance/gate/p1.yaml, kn-dev spec p1/12) runs it on both topologies;
# README.md in this folder has its status. kn-core's provision tests check the same
# rows in-process.
#
# It creates one tenant through the platform tenant API (curl, PLATFORM_TOKEN), then reads the
# rows provisioning wrote as a superuser, like the other probes here (it sources lib.sh): the
# data schema name, the package install, the admin user and the profile grants have no HTTP surface
# that shows them together. Kelta Next has no tenant delete (spec 02 Q11): the created tenant is
# set DECOMMISSIONED on exit and its row stays.
#
# Cases:
#   a created tenant is ACTIVE with its data schema name       R3, C7
#   a created tenant has the current core package              R3
#   a created tenant has one admin on the admin profile        R4, C8
#   provisioning stamps no actor in the new tenant             C26 (review finding 21)
#   profile grants are installed read-only                     C17
#   a failed create leaves nothing                             C1
#   tenancy.admin-profile refuses a name that is not a core    C8 (review finding 14;
#     profile                                                     ALLOW_MUTATION=1)
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   PLATFORM_BASE_URL   required. "<edge>/<slug of a tenant the platform admin belongs to>".
#   PLATFORM_TOKEN      required. Bearer token of a platform admin (spec C10).
#   ALLOW_MUTATION      optional. "1" runs the admin-profile case, which tries to point the
#                       platform setting tenancy.admin-profile at a missing profile. The stack
#                       must refuse it; if it does not, every tenant created meanwhile fails
#                       until the case restores the setting: use a throwaway stack.
#   KN_SLICES           optional. Comma-separated Phase 1 slices the stack has built (as in
#   KN_PHASE            ../api/support/tenancy.ts). Unset, or KN_PHASE 2 or later, means every slice.
#
# Needs bash 3.2+, psql 15+, curl, jq, Python 3.
set -euo pipefail

CASES=(
  "a created tenant is ACTIVE with its data schema name"
  "a created tenant has the current core package"
  "a created tenant has one admin on the admin profile"
  "provisioning stamps no actor in the new tenant"
  "profile grants are installed read-only"
  "a failed create leaves nothing"
  "tenancy.admin-profile refuses a name that is not a core profile"
)

# The slice gate (../api/support/tenancy.ts `slicesBuilt`): "6" and "06" name the same slice. It
# runs before lib.sh, which needs the database variables.
NEEDED_SLICES=(06 09a 10)
slice_id() {
  local id; id="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')"
  id="${id//[[:space:]]/}"
  if [[ "$id" =~ ^[0-9][a-z]?$ ]]; then id="0$id"; fi
  printf '%s' "$id"
}
if [[ -n "${KN_SLICES:-}" ]] && (( ${KN_PHASE:-1} < 2 )); then
  BUILT_SLICES=' '
  IFS=',' read -r -a LISTED_SLICES <<<"$KN_SLICES"
  for listed in "${LISTED_SLICES[@]}"; do BUILT_SLICES+="$(slice_id "$listed") "; done
  for needed in "${NEEDED_SLICES[@]}"; do
    if [[ "$BUILT_SLICES" != *" $needed "* ]]; then
      for case_name in "${CASES[@]}"; do
        printf 'SKIP   %s: %s\n' "$case_name" "runs when 06 / 09a / 10 land (KN_SLICES=$KN_SLICES)"
      done
      exit 0
    fi
  done
fi

# shellcheck source-path=SCRIPTDIR source=lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/lib.sh}"

: "${PLATFORM_BASE_URL:?set PLATFORM_BASE_URL}" "${PLATFORM_TOKEN:?set PLATFORM_TOKEN}"
PLATFORM_BASE_URL="${PLATFORM_BASE_URL%/}"
HTTP_TIMEOUT="${HTTP_TIMEOUT:-60}"

# api <method> <path> [json body]: prints the HTTP status, a newline, then the body.
api() {
  local method="$1" path="$2" body="${3:-}" args=()
  args=(-sS --max-time "$HTTP_TIMEOUT" -X "$method" -H "Authorization: Bearer $PLATFORM_TOKEN"
    -H 'Accept: application/vnd.api+json' -w '\n%{http_code}')
  if [[ -n "$body" ]]; then args+=(-H 'Content-Type: application/vnd.api+json' --data "$body"); fi
  local out
  out="$(curl "${args[@]}" "$PLATFORM_BASE_URL$path")"
  printf '%s\n%s\n' "${out##*$'\n'}" "${out%$'\n'*}"
}

slug_for() { printf 'acc-p106-%s' "$(rand_hex 5)"; }

create_body() {
  jq -cn --arg slug "$1" '{data: {type: "tenants", attributes: {slug: $slug, name: ("Acceptance " + $slug), adminEmail: ("acc-" + $slug + "@example.com")}}}'
}

created_ids=()
decommission() {
  local id
  for id in ${created_ids[@]+"${created_ids[@]}"}; do
    api PATCH "/api/admin/tenants/$id" \
      "$(jq -cn --arg id "$id" '{data: {type: "tenants", id: $id, attributes: {status: "DECOMMISSIONED"}}}')" >/dev/null || true
  done
}
on_exit decommission

# --- create one tenant ----------------------------------------------------------------------

slug="$(slug_for)"
reply="$(api POST /api/admin/tenants "$(create_body "$slug")")"
status="${reply%%$'\n'*}"
body="${reply#*$'\n'}"
if [[ "$status" != 201 ]]; then
  fail "create a tenant" "POST /api/admin/tenants answered $status: $body"
  finish
fi
created_id="$(jq -er '.data.id' <<<"$body")"
created_ids+=("$created_id")
# Public resource IDs stay typed for HTTP; decode them only for catalog queries (p10/09).
admin_user_id="$(stored_wire_id usr "$(jq -er '.meta.adminUserId' <<<"$body")")"
created_uuid="$(stored_wire_id tnt "$created_id")"
id_sql="$(sql_lit "$created_uuid")::uuid"

# --- a created tenant is ACTIVE with its data schema name -------------------------------------
# Provisioning writes the name only; slice 07's DDL engine creates the schema on first use (spec
# 07 Storage contract 1), so the schema itself is not checked here.

case_name="a created tenant is ACTIVE with its data schema name"
row="$(admin_sql "SELECT status, data_schema FROM tenant WHERE id = $id_sql")"
expected_schema="t_$(admin_sql "SELECT replace(slug, '-', '_') FROM tenant WHERE id = $id_sql")"
IFS='|' read -r t_status t_schema <<<"$row"
if [[ "$t_status" == ACTIVE && "$t_schema" == "$expected_schema" ]]; then
  pass "$case_name" "$t_schema"
else
  fail "$case_name" "status=$t_status data_schema=$t_schema (want ACTIVE, $expected_schema)"
fi

# --- a created tenant has the current core package --------------------------------------------

case_name="a created tenant has the current core package"
row="$(admin_sql "SELECT i.package_hash = s.package_hash
                  FROM package_install i JOIN package_state s ON s.package_key = i.package_key
                  WHERE i.tenant_id = $id_sql AND i.package_key = 'core'")"
if [[ "$row" == t ]]; then
  pass "$case_name"
else
  fail "$case_name" "package_install for core: '${row:-missing}' (want the package_state hash)"
fi

# --- a created tenant has one admin on the admin profile --------------------------------------

case_name="a created tenant has one admin on the admin profile"
setting="$(api GET /api/admin/settings/tenancy.admin-profile)"
admin_profile="$(jq -r '.data.attributes.value // empty' <<<"${setting#*$'\n'}" 2>/dev/null || true)"
admin_profile="${admin_profile:-System Administrator}"
row="$(admin_sql "SELECT count(*), count(*) FILTER (WHERE u.id = $(sql_lit "$admin_user_id")::uuid
                                   AND u.status = 'ACTIVE' AND u.user_type = 'INTERNAL' AND u.username IS NULL
                                   AND p.name = $(sql_lit "$admin_profile"))
                  FROM platform_user u LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id
                  WHERE u.tenant_id = $id_sql")"
IFS='|' read -r users matching <<<"$row"
if [[ "$users" == 1 && "$matching" == 1 ]]; then
  pass "$case_name" "$admin_profile"
else
  fail "$case_name" "users=$users matching=$matching (want one ACTIVE INTERNAL user, no username, on '$admin_profile', id = meta.adminUserId)"
fi

# --- provisioning stamps no actor in the new tenant ------------------------------------------
# A platform-admin write stamps NULL in the target tenant (spec C26, review finding 21): another
# tenant's user id never shows in this tenant's audit columns.

case_name="provisioning stamps no actor in the new tenant"
row="$(admin_sql "SELECT count(*) FILTER (WHERE created_by IS NOT NULL OR updated_by IS NOT NULL)
                  FROM platform_user WHERE tenant_id = $id_sql")"
if [[ "$row" == 0 ]]; then
  pass "$case_name"
else
  fail "$case_name" "$row users of the new tenant carry a created_by or updated_by (want none)"
fi

# --- profile grants are installed read-only ---------------------------------------------------
# Phase 1 ships every profile x permission row with `granted` (spec p1/06 X1). From slice p2/04 a
# row is the grant: only held rows, no `granted` column, and Minimum Access has none (spec p2/04
# C2), so the case checks that shape under its own name.

p204_built() {
  local phase="${KN_PHASE:-1}"
  (( phase >= 3 )) && return 0
  (( phase == 2 )) || return 1
  [[ -z "${KN_SLICES:-}" ]] && return 0
  [[ ",${KN_SLICES// /}," == *",p2/04,"* ]]
}

if p204_built; then
  case_name="profile grants are installed as held rows"
  row="$(admin_sql "SELECT count(*) FILTER (WHERE p.name = $(sql_lit "$admin_profile") AND g.permission_name = 'API_ACCESS'),
                           count(*) FILTER (WHERE g.permission_name = 'MANAGE_TENANTS'),
                           count(DISTINCT g.profile_id),
                           (SELECT count(*) FROM information_schema.columns
                             WHERE table_name = 'profile_system_permission' AND column_name = 'granted')
                    FROM profile_system_permission g JOIN profile p ON p.tenant_id = g.tenant_id AND p.id = g.profile_id
                    WHERE g.tenant_id = $id_sql")"
  IFS='|' read -r admin_api manage_tenants profiles_with_rows granted_columns <<<"$row"
  if [[ "$admin_api" == 1 && "$manage_tenants" == 0 && "$profiles_with_rows" -ge 6 && "$granted_columns" == 0 ]]; then
    pass "$case_name" "$profiles_with_rows profiles"
  else
    fail "$case_name" "admin API_ACCESS rows=$admin_api MANAGE_TENANTS rows=$manage_tenants profiles=$profiles_with_rows granted columns=$granted_columns (want 1, 0, >= 6, 0)"
  fi
  # Who may write grants is acceptance/authz/'s (spec p2/04 C5, C8).
else
  case_name="profile grants are installed read-only"
  row="$(admin_sql "SELECT count(*) FILTER (WHERE p.name = $(sql_lit "$admin_profile") AND g.permission_name = 'API_ACCESS' AND g.granted),
                           count(*) FILTER (WHERE g.permission_name = 'MANAGE_TENANTS'),
                           count(DISTINCT g.profile_id)
                    FROM profile_system_permission g JOIN profile p ON p.tenant_id = g.tenant_id AND p.id = g.profile_id
                    WHERE g.tenant_id = $id_sql")"
  IFS='|' read -r admin_api manage_tenants profiles_with_rows <<<"$row"
  if [[ "$admin_api" == 1 && "$manage_tenants" == 0 && "$profiles_with_rows" -ge 7 ]]; then
    pass "$case_name" "$profiles_with_rows profiles"
  else
    fail "$case_name" "admin API_ACCESS rows=$admin_api MANAGE_TENANTS rows=$manage_tenants profiles=$profiles_with_rows (want 1, 0, >= 7)"
  fi
  # The read-only part is the API's: ../api/tests/system-collections.spec.ts
  # (`profile-system-permissions is read-only`) covers it.
fi

# --- a failed create leaves nothing ----------------------------------------------------------
# The admin email fails the users pattern (R12) after the tenant row and the core package are
# written (Tenant lifecycle contract steps 2-4), so the whole transaction must roll back. An
# implementation that checks the email first passes too; kn-core's
# provision::tests::failure_rolls_back_everything covers a failure at every step.

case_name="a failed create leaves nothing"
bad_slug="$(slug_for)"
bad_body="$(jq -cn --arg slug "$bad_slug" '{data: {type: "tenants", attributes: {slug: $slug, name: ("Acceptance " + $slug), adminEmail: "not-an-email"}}}')"
reply="$(api POST /api/admin/tenants "$bad_body")"
status="${reply%%$'\n'*}"
if [[ "$status" == 201 ]]; then
  created_ids+=("$(jq -r '.data.id' <<<"${reply#*$'\n'}")")
fi
rows="$(admin_sql "SELECT count(*) FROM tenant WHERE slug = $(sql_lit "$bad_slug")")"
if [[ "$status" == 400 && "$rows" == 0 ]]; then
  pass "$case_name" "answered $status"
else
  fail "$case_name" "answered $status, tenant rows with the slug: $rows (want 400, 0)"
fi

# --- tenancy.admin-profile refuses a name that is not a core profile --------------------------
# Spec Q8 (review finding 14): a value check refuses it at write, so a bad value can never make
# every create answer 500.

case_name="tenancy.admin-profile refuses a name that is not a core profile"
if [[ "${ALLOW_MUTATION:-}" != 1 ]]; then
  skip "$case_name" "writes a platform setting if the stack wrongly accepts it; set ALLOW_MUTATION=1 on a throwaway stack"
else
  # The platform value is a `setting-values` resource (spec p2/40 → Settings): PATCH the stored
  # one, or POST one; a write the stack wrongly accepts is undone (the old value back, or the new
  # one removed).
  values="$(api GET '/api/admin/setting-values?filter%5Bkey%5D=tenancy.admin-profile&filter%5Bscope%5D=platform')"
  stored="$(jq -c '[.data[]? | select(.attributes.key == "tenancy.admin-profile" and .attributes.scope == "platform")][0] // empty' \
    <<<"${values#*$'\n'}" 2>/dev/null || true)"
  stored_id="$(jq -r '.id // empty' <<<"${stored:-null}" 2>/dev/null || true)"
  missing="acc-p106 missing profile $(rand_hex 4)"
  if [[ -n "$stored_id" ]]; then
    put="$(api PATCH "/api/admin/setting-values/$stored_id" \
      "$(jq -cn --arg id "$stored_id" --arg v "$missing" '{data: {type: "setting-values", id: $id, attributes: {value: $v}}}')")"
  else
    put="$(api POST /api/admin/setting-values \
      "$(jq -cn --arg v "$missing" '{data: {type: "setting-values", attributes: {key: "tenancy.admin-profile", scope: "platform", value: $v}}}')")"
  fi
  restore_setting() {
    if [[ -n "$stored_id" ]]; then
      api PATCH "/api/admin/setting-values/$stored_id" \
        "$(jq -c --arg id "$stored_id" '{data: {type: "setting-values", id: $id, attributes: {value: .attributes.value}}}' <<<"$stored")" \
        >/dev/null || true
    else
      created_id="$(jq -r '.data.id // empty' <<<"${put#*$'\n'}" 2>/dev/null || true)"
      [[ -n "$created_id" ]] && { api DELETE "/api/admin/setting-values/$created_id" >/dev/null || true; }
    fi
  }
  put_status="${put%%$'\n'*}"
  if [[ "$put_status" == 400 ]]; then
    pass "$case_name"
  else
    restore_setting
    fail "$case_name" "the write answered $put_status (want 400): ${put#*$'\n'}"
  fi
fi

finish
