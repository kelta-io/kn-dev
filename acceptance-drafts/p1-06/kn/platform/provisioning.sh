#!/usr/bin/env bash
# P1.06 — tenant provisioning as the database sees it (spec:
# kn-dev/specs/p1/06-tenants-users-me.md, Tenant lifecycle contract, R3, R4, C1, C7, C8, C17).
#
# Draft for kn-acceptance `kn/platform/` (Kelta Next suite), Kelta Next only. Status: not yet
# run.
#
# It creates one tenant through the platform tenant API (curl, PLATFORM_TOKEN), then reads the
# rows provisioning wrote as a superuser, like the P1.02 probes (it sources their lib.sh): the
# data schema name, the package install, the admin user and the profile grants have no HTTP surface
# that shows them together. Kelta Next has no tenant delete (spec 02 Q11): the created tenant is
# set DECOMMISSIONED on exit and its row stays.
#
# Cases:
#   a created tenant is ACTIVE with its data schema name       R3, C7
#   a created tenant has the current core package              R3
#   a created tenant has one admin on the admin profile        R4, C8
#   profile grants are installed read-only                     C17
#   a failed create leaves nothing                             C1 (ALLOW_MUTATION=1)
#
# Environment: lib.sh's connection variables (PROBE_PASSWORD is not needed), plus
#   PLATFORM_BASE_URL   required. "<edge>/<slug of a tenant the platform admin belongs to>".
#   PLATFORM_TOKEN      required. Bearer token of a platform admin (spec C10).
#   ALLOW_MUTATION      optional. "1" runs the failed-create case, which points the platform
#                       setting tenancy.admin-profile at a missing profile for a moment. Every
#                       tenant created on the stack meanwhile fails: use a throwaway stack.
#   KN_PLATFORM_LIB     optional. Path of P1.02's lib.sh (default: its place in kn-dev's
#                       acceptance-drafts; in kn-acceptance `kn/platform/` it sits next to this
#                       script, so set it there).
#
# Needs bash 4.4+, psql 15+, curl, jq, GNU coreutils.
set -euo pipefail

# shellcheck source=../../../p1-02/lib.sh
source "${KN_PLATFORM_LIB:-$(dirname "$0")/../../../p1-02/lib.sh}"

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

created_id=""
decommission() {
  if [[ -n "$created_id" ]]; then
    api PATCH "/api/admin/tenants/$created_id" \
      "$(jq -cn --arg id "$created_id" '{data: {type: "tenants", id: $id, attributes: {status: "DECOMMISSIONED"}}}')" >/dev/null || true
  fi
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
created_id="$(jq -r '.data.id' <<<"$body")"
admin_user_id="$(jq -r '.meta.adminUserId // empty' <<<"$body")"
id_sql="$(sql_lit "$created_id")::uuid"

# --- a created tenant is ACTIVE with its data schema name -------------------------------------
# Provisioning writes the name only; slice 07's DDL engine creates the schema on first use (spec
# 07 Storage contract 1), so the schema itself is not checked here.

case_name="a created tenant is ACTIVE with its data schema name"
row="$(admin_sql "SELECT status, data_schema FROM tenant WHERE id = $id_sql")"
expected_schema="t_${created_id//-/}"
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
row="$(admin_sql "SELECT count(*), count(*) FILTER (WHERE u.id = $(sql_lit "${admin_user_id:-00000000-0000-0000-0000-000000000000}")::uuid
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

# --- profile grants are installed read-only ---------------------------------------------------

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
# The read-only part is the API's: kn/api/system-collections (spec 03 R4) covers
# profile-system-permissions once it is listed there.

# --- a failed create leaves nothing ----------------------------------------------------------

case_name="a failed create leaves nothing"
if [[ "${ALLOW_MUTATION:-}" != 1 ]]; then
  skip "$case_name" "points tenancy.admin-profile at a missing profile; set ALLOW_MUTATION=1 on a throwaway stack"
else
  restore_setting() {
    api DELETE /api/admin/settings/tenancy.admin-profile/platform >/dev/null || true
  }
  on_exit restore_setting
  missing="acc-p106 missing profile $(rand_hex 4)"
  put="$(api PUT /api/admin/settings/tenancy.admin-profile/platform \
    "$(jq -cn --arg v "$missing" '{data: {type: "setting-values", attributes: {value: $v}}}')")"
  if [[ "${put%%$'\n'*}" != 200 ]]; then
    fail "$case_name" "could not set tenancy.admin-profile: ${put}"
  else
    sleep 2 # the setting reaches every replica within 1 s (spec 04 C16)
    bad_slug="$(slug_for)"
    reply="$(api POST /api/admin/tenants "$(create_body "$bad_slug")")"
    status="${reply%%$'\n'*}"
    # The failed tenant's id is unknown, so the user check looks for the admin email.
    left="$(admin_sql "SELECT (SELECT count(*) FROM tenant WHERE slug = $(sql_lit "$bad_slug")),
                              (SELECT count(*) FROM platform_user WHERE email = $(sql_lit "acc-$bad_slug@example.com"))")"
    IFS='|' read -r rows users <<<"$left"
    if [[ "$status" =~ ^5 && "$rows" == 0 && "$users" == 0 ]]; then
      pass "$case_name" "answered $status"
    else
      fail "$case_name" "answered $status, tenant rows with the slug: $rows, admin users: $users (want a 5xx, 0, 0)"
    fi
  fi
  restore_setting
fi

finish
