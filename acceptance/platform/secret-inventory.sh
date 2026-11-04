# shellcheck shell=bash
# Dynamic credentials enter the private gate inventory before use. Standalone runs are unchanged.
remember_secret() {
  [[ -n "${KN_GATE_SECRETS:-}" && -n "${1:-}" ]] || return 0
  local inventory_cli
  inventory_cli="$(cd "$(dirname "${BASH_SOURCE[0]}")/../gate" && pwd)/register-secret.mjs"
  printf '%s' "$1" | node "$inventory_cli" record
}
