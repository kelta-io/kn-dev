#!/usr/bin/env bash
# P5.23 — the MCP smoke (kn-dev spec p5/23 C11): a real MCP client, end to end, against tenant A's
# kn-mcp route in the gate stack.
#
# The suite's cases speak JSON-RPC through their own helpers (support/mcp.ts); this probe proves a
# third-party client works: the official TypeScript SDK `@modelcontextprotocol/sdk`, pinned in
# this suite's package-lock.json (the runner image installs the suite with npm ci), through
# ./mcp-smoke.mjs, over Streamable HTTP at revision 2025-11-25 (spec p5/14 C8, C9). The endpoint is
# `{API_BASE_URL}/modules/kn-mcp` (spec p5/14 C6).
#
# Steps, one line each (6 PASS lines when every step passes):
#   PASS   mcp-smoke › initialize (2025-11-25, kn-mcp <version>)       as tenant A's admin
#   PASS   mcp-smoke › tools/list (<n> tools)                          it lists list_collections
#   PASS   mcp-smoke › tools/call list_collections (<n> collections)   a read tool's result
#   PASS   mcp-smoke › resources/list (<n> resources)                  it lists kn://collections
#   PASS   mcp-smoke › delegated tools/call list_collections (<n> collections)
#                      as the probe's own disposable user (MCP_SMOKE_TOKEN), through the delegated
#                      token core mints for kn-mcp (spec p5/01 C10)
#   PASS   mcp-smoke › tools/call refused after the suspension (HTTP 401)
#                      tenant A's admin sets the user INACTIVE (`PATCH /api/users/{id}`); the next
#                      call as that user is refused (spec p5/01 C14, C16), within
#                      MCP_SMOKE_REFUSE_SECONDS
# Anything else prints `FAIL   mcp-smoke › <step>: <why>` and stops the probe (every later step
# needs the one before it): a protocol other than 2025-11-25, a server that is not kn-mcp, a missing
# tool or resource, a tool error, an HTTP error, a disposable user who is tenant A's admin, a
# suspension other than 200, or a call still accepted after the suspension. The script exits 1 on
# any FAIL, 2 on a missing variable.
#
# The disposable user is the probe's own, never SESSION_TOKEN's (acceptance/auth's): the probe
# leaves it INACTIVE, so a second run needs a new one. Both tokens are registered in the run's
# secret inventory (REGISTER_SECRET) before anything is sent; they reach the client in its
# environment only, never argv, and no line printed holds them.
#
# Environment:
#   API_BASE_URL              required. Tenant A's base URL, `<edge origin>/<slug>` (as the suite's cases)
#   API_TOKEN                 required. An access token of tenant A's admin (env.sh `admin_a`): the
#                             first four steps and the suspension
#   MCP_SMOKE_TOKEN           required. An access token of a disposable tenant A user with
#                             KN_MCP__USE and API_ACCESS (a Standard User), from a fresh sign-in
#                             with a first-party client; the probe suspends this user
#   REGISTER_SECRET           acceptance/gate/register-secret.mjs, or empty to register nothing (local)
#   MCP_URL                   the endpoint (default `$API_BASE_URL/modules/kn-mcp`)
#   MCP_SMOKE_TIMEOUT_MS      milliseconds per request (default 30000)
#   MCP_SMOKE_REFUSE_SECONDS  how long a call may still be accepted after the suspension (default 30)
#   MCP_SMOKE_RUN_SECONDS     the whole client's limit (default 300)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
for name in API_BASE_URL API_TOKEN MCP_SMOKE_TOKEN; do
  [[ -n "${!name:-}" ]] || { printf 'mcp-smoke: set %s (see the header)\n' "$name" >&2; exit 2; }
done
RUN_SECONDS="${MCP_SMOKE_RUN_SECONDS:-300}"
[[ "$RUN_SECONDS" =~ ^[0-9]+$ ]] || { printf 'mcp-smoke: MCP_SMOKE_RUN_SECONDS must be a number of seconds\n' >&2; exit 2; }

# Registered first: nothing below may see a token before the inventory holds it.
if [[ -n "${REGISTER_SECRET:-}" ]]; then
  for name in API_TOKEN MCP_SMOKE_TOKEN; do
    printf '%s' "${!name}" | node "$REGISTER_SECRET" record \
      || { printf 'mcp-smoke: the secret inventory is incomplete\n' >&2; exit 1; }
  done
fi

work="$(mktemp -d)" || { printf 'mcp-smoke: cannot make a work directory\n' >&2; exit 2; }
chmod 700 "$work"
# bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap: only a run
# that reached its end, FINISHED, may pass.
trap 'rc=$?; rm -rf "$work"; [[ $rc != 0 || -n "${FINISHED:-}" ]] || exit 1' EXIT

rc=0
timeout -k 10 "$RUN_SECONDS" node "$HERE/mcp-smoke.mjs" >"$work/out" 2>"$work/err" || rc=$?
cat "$work/out"
if ((rc != 0)) && ! grep -q '^FAIL' "$work/out"; then
  # The client died before it could name a step (a missing SDK, the run limit): its last stderr
  # line, with either token cut out in case a stack trace held one.
  last="$(tail -n 1 "$work/err")"
  last="${last//"$API_TOKEN"/[redacted]}"
  last="${last//"$MCP_SMOKE_TOKEN"/[redacted]}"
  printf 'FAIL   mcp-smoke › the client: exit %s: %s\n' "$rc" "${last:0:200}"
fi
((rc == 0)) || exit 1
FINISHED=1
exit 0
