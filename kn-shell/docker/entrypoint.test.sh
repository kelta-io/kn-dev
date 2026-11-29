#!/bin/sh
# The entrypoint's checks (spec p1/11 test map C2: `config/entrypoint.test.sh › an invalid
# issuer base stops the container`). Runs docker/entrypoint.sh --print; no container needed.
set -u

here=$(cd "$(dirname "$0")" && pwd)
entrypoint="$here/entrypoint.sh"
failures=0

run() {
  # run <issuer> <client id or "-" for unset> <version>
  if [ "$2" = - ]; then
    env -u KN_SHELL_CLIENT_ID KELTA_AUTH_ISSUER_URI="$1" sh "$entrypoint" --print "$3" 2>&1
  else
    env KELTA_AUTH_ISSUER_URI="$1" KN_SHELL_CLIENT_ID="$2" sh "$entrypoint" --print "$3" 2>&1
  fi
}

accepts() {
  # accepts <issuer> <client id or -> <version> <expected json>
  if out=$(run "$1" "$2" "$3") && [ "$out" = "$4" ]; then
    printf 'ok   accepts %s\n' "$1"
  else
    printf 'FAIL accepts %s: %s\n' "$1" "$out"
    failures=$((failures + 1))
  fi
}

refuses() {
  # refuses <issuer> <client id or -> <version> <message fragment>
  if out=$(run "$1" "$2" "$3"); then
    printf 'FAIL refuses %s / %s / %s: it printed %s\n' "$1" "$2" "$3" "$out"
    failures=$((failures + 1))
  else
    case $out in
      *"$4"*) printf 'ok   refuses %s / %s / %s\n' "$1" "$2" "$3" ;;
      *)
        printf 'FAIL refuses %s: wrong message: %s\n' "$1" "$out"
        failures=$((failures + 1))
        ;;
    esac
  fi
}

accepts 'https://example.com/auth' - 1.4.0 \
  '{"issuerBase":"https://example.com/auth","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"1.4.0"}'
accepts 'https://auth.example.com' custom-client 0.1.0 \
  '{"issuerBase":"https://auth.example.com","clientId":"custom-client","nativeClientId":"kelta-native","version":"0.1.0"}'
accepts 'https://auth.example.com:8443/a/b' - 0.1.0-rc.1 \
  '{"issuerBase":"https://auth.example.com:8443/a/b","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"0.1.0-rc.1"}'
accepts 'http://localhost:8080/auth' - 0.1.0 \
  '{"issuerBase":"http://localhost:8080/auth","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"0.1.0"}'
accepts 'http://LOCALHOST/auth' - 0.1.0 \
  '{"issuerBase":"http://LOCALHOST/auth","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"0.1.0"}'
accepts 'http://auth.app.localhost:8080' - 0.1.0 \
  '{"issuerBase":"http://auth.app.localhost:8080","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"0.1.0"}'
accepts 'http://127.0.0.1:8080/auth' - 0.1.0 \
  '{"issuerBase":"http://127.0.0.1:8080/auth","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"0.1.0"}'
accepts 'http://[::1]:8080/auth' - 0.1.0 \
  '{"issuerBase":"http://[::1]:8080/auth","clientId":"kelta-platform","nativeClientId":"kelta-native","version":"0.1.0"}'

refuses '' - 0.1.0 'KELTA_AUTH_ISSUER_URI is required'
refuses 'example.com/auth' - 0.1.0 'absolute http:// or https:// URL'
refuses 'ftp://example.com/auth' - 0.1.0 'absolute http:// or https:// URL'
refuses 'http://example.com/auth' - 0.1.0 'http is allowed only on a loopback host'
refuses 'http://localhost.example.com/auth' - 0.1.0 'http is allowed only on a loopback host'
refuses 'http://127.0.0.256/auth' - 0.1.0 'http is allowed only on a loopback host'
refuses 'http://10.0.0.1/auth' - 0.1.0 'http is allowed only on a loopback host'
refuses 'https://user:pw@example.com/auth' - 0.1.0 'must not carry userinfo'
refuses 'https://example.com/auth?x=1' - 0.1.0 'must not carry a query or a fragment'
refuses 'https://example.com/auth#x' - 0.1.0 'must not carry a query or a fragment'
refuses 'https://example.com/auth/' - 0.1.0 'must not end with a slash'
refuses 'https://example.com/' - 0.1.0 'must not end with a slash'
refuses 'https:///auth' - 0.1.0 'must name a host'
refuses 'https://:8443/auth' - 0.1.0 'must name a valid host'
refuses 'https://exa mple.com' - 0.1.0 'must name a valid host'
refuses 'https://example.com:99999/auth' - 0.1.0 'port from 1 to 65535'
refuses 'https://example.com:/auth' - 0.1.0 'numeric port'
refuses 'https://example.com/a"b' - 0.1.0 'plain path'
refuses 'https://example.com/a/../b' - 0.1.0 'plain path'
refuses 'https://example.com//auth' - 0.1.0 'plain path'
refuses 'https://example.com/auth' 'bad id' 0.1.0 'KN_SHELL_CLIENT_ID'
refuses 'https://example.com/auth' 'a"b' 0.1.0 'KN_SHELL_CLIENT_ID'
refuses 'https://example.com/auth' - '' 'image version'
refuses 'https://example.com/auth' - '1.0"' 'image version'

# Kn-dev spec p8/03 R1: the native apps' client, `kelta-native` unless set.
if out=$(env -u KN_SHELL_CLIENT_ID KELTA_AUTH_ISSUER_URI=https://example.com/auth KN_SHELL_NATIVE_CLIENT_ID=kelta-native-beta sh "$entrypoint" --print 1.0.0 2>&1) \
  && [ "$out" = '{"issuerBase":"https://example.com/auth","clientId":"kelta-platform","nativeClientId":"kelta-native-beta","version":"1.0.0"}' ]; then
  echo 'ok   accepts KN_SHELL_NATIVE_CLIENT_ID'
else
  printf 'FAIL accepts KN_SHELL_NATIVE_CLIENT_ID: %s\n' "$out"
  failures=$((failures + 1))
fi
if out=$(env -u KN_SHELL_CLIENT_ID KELTA_AUTH_ISSUER_URI=https://example.com/auth KN_SHELL_NATIVE_CLIENT_ID='bad id' sh "$entrypoint" --print 1.0.0 2>&1); then
  printf 'FAIL refuses KN_SHELL_NATIVE_CLIENT_ID: it printed %s\n' "$out"
  failures=$((failures + 1))
else
  case $out in
    *KN_SHELL_NATIVE_CLIENT_ID*) echo 'ok   refuses KN_SHELL_NATIVE_CLIENT_ID' ;;
    *) printf 'FAIL refuses KN_SHELL_NATIVE_CLIENT_ID: wrong message: %s\n' "$out"; failures=$((failures + 1)) ;;
  esac
fi

if [ "$failures" -ne 0 ]; then
  printf '%s entrypoint check(s) failed\n' "$failures"
  exit 1
fi
echo 'entrypoint: every check passed'
