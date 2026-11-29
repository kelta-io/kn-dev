#!/bin/sh
# kn-shell's entrypoint (spec p1/11 → Runtime config; Q7). It validates the two runtime values,
# writes /tmp/kn-shell/config.json, and only then starts nginx, so a listening shell always
# has a valid config. A missing or invalid value stops the container (agent guide rule 6).
#
#   entrypoint.sh                     validate, write the config, exec nginx
#   entrypoint.sh --print <version>   validate and print the config (docker/entrypoint.test.sh)
#
# Security path (rule 10): this file decides where the browser sends credentials.
set -eu

CONFIG_DIR=/tmp/kn-shell
VERSION_FILE=/etc/kn-shell/version

fail() {
  printf 'kn-shell: %s\n' "$1" >&2
  exit 1
}

# 127.0.0.0/8 spelled as four decimal octets.
is_loopback_ipv4() {
  case $1 in
    127.*) ;;
    *) return 1 ;;
  esac
  case $1 in
    *[!0-9.]* | *..* | *.) return 1 ;;
  esac
  old_ifs=$IFS
  IFS=.
  # shellcheck disable=SC2086 # split on dots; the value holds only digits and dots
  set -- $1
  IFS=$old_ifs
  [ $# -eq 4 ] || return 1
  for octet do
    if [ ${#octet} -gt 3 ] || [ "$octet" -gt 255 ]; then
      return 1
    fi
  done
}

# The rules kn-identity and kn-edge apply to the same variable (spec p1/09a → Bootstrap config):
# absolute; https, or http only on a loopback host (localhost, *.localhost, 127.0.0.0/8,
# [::1]); no userinfo, query, fragment or trailing slash; a path is allowed. This check is
# stricter about spelling (an ASCII host, a plain path), so a value it refuses stops the
# container rather than running with a value another service reads differently.
check_issuer() {
  name=KELTA_AUTH_ISSUER_URI
  value=$1
  [ -n "$value" ] || fail "$name is required"
  case $value in
    https://*) scheme=https rest=${value#https://} ;;
    http://*) scheme=http rest=${value#http://} ;;
    *) fail "$name must be an absolute http:// or https:// URL" ;;
  esac
  case $value in
    *'?'* | *'#'*) fail "$name must not carry a query or a fragment" ;;
    */) fail "$name must not end with a slash" ;;
  esac
  authority=${rest%%/*}
  if [ "$authority" = "$rest" ]; then
    path=
  else
    path=/${rest#*/}
  fi
  case $authority in
    '') fail "$name must name a host" ;;
    *@*) fail "$name must not carry userinfo" ;;
  esac
  case $authority in
    '['*)
      host=${authority%%]*}]
      port=${authority#"$host"}
      inner=${host#?}
      inner=${inner%?}
      case $inner in
        '' | *[!0-9A-Fa-f:.]*) fail "$name must name a valid host" ;;
      esac
      ;;
    *)
      host=${authority%%:*}
      port=${authority#"$host"}
      case $host in
        '' | .* | *. | *..* | *[!A-Za-z0-9.-]*) fail "$name must name a valid host" ;;
      esac
      ;;
  esac
  case $port in
    '') ;;
    :*)
      digits=${port#:}
      case $digits in
        '' | *[!0-9]*) fail "$name must carry a numeric port" ;;
      esac
      if [ ${#digits} -gt 5 ] || [ "$digits" -lt 1 ] || [ "$digits" -gt 65535 ]; then
        fail "$name must carry a port from 1 to 65535"
      fi
      ;;
    *) fail "$name must name a valid host" ;;
  esac
  if [ "$scheme" = http ]; then
    lower=$(printf '%s' "$host" | tr '[:upper:]' '[:lower:]')
    case $lower in
      localhost | *.localhost | '[::1]') ;;
      *) is_loopback_ipv4 "$lower" || fail "$name must be https; http is allowed only on a loopback host" ;;
    esac
  fi
  case $path in
    *[!A-Za-z0-9._~%/-]*) fail "$name must have a plain path (letters, digits and . _ ~ % / -)" ;;
  esac
  case $path/ in
    *//* | */./* | */../*) fail "$name must have a plain path (no empty, . or .. segments)" ;;
  esac
}

# check_client_id <variable name> <value>
check_client_id() {
  case $2 in
    '' | *[!A-Za-z0-9._-]*) fail "$1 may hold only letters, digits, '.', '_' and '-'" ;;
  esac
  [ ${#2} -le 128 ] || fail "$1 must be at most 128 characters"
}

check_version() {
  case $1 in
    '' | *[!0-9A-Za-z.+-]*) fail "the image version must be a semantic version" ;;
  esac
}

# Every value is checked against a character set with no quote or backslash, so it needs no
# JSON escaping.
config_json() {
  printf '{"issuerBase":"%s","clientId":"%s","nativeClientId":"%s","version":"%s"}\n' "$1" "$2" "$3" "$4"
}

issuer=${KELTA_AUTH_ISSUER_URI-}
client_id=${KN_SHELL_CLIENT_ID:-kelta-platform}
# The native apps' client (kn-dev spec p8/03 R1), for the apple renderer before sign-in.
native_client_id=${KN_SHELL_NATIVE_CLIENT_ID:-kelta-native}

if [ "${1-}" = --print ]; then
  version=${2-}
else
  [ -r "$VERSION_FILE" ] || fail "$VERSION_FILE is missing"
  version=$(cat "$VERSION_FILE")
fi

check_issuer "$issuer"
check_client_id KN_SHELL_CLIENT_ID "$client_id"
check_client_id KN_SHELL_NATIVE_CLIENT_ID "$native_client_id"
check_version "$version"

if [ "${1-}" = --print ]; then
  config_json "$issuer" "$client_id" "$native_client_id" "$version"
  exit 0
fi

mkdir -p "$CONFIG_DIR"
tmp=$(mktemp "$CONFIG_DIR/config.json.XXXXXX")
config_json "$issuer" "$client_id" "$native_client_id" "$version" > "$tmp"
chmod 0644 "$tmp"
mv -f "$tmp" "$CONFIG_DIR/config.json"

exec nginx -g 'daemon off;'
