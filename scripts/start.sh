#!/bin/sh
# Starts Kelta Next on this computer, with no source code (spec ops/dev-quickstart, part D):
#
#   curl -fsSL https://kelta.io/kn/start.sh | sh
#   curl -fsSL https://kelta.io/kn/start.sh | sh -s -- --no-open
#
# It reads which version kn-dev's main branch pins (distribution.yaml), fetches that version's own
# `dev` into ~/.kelta-next (KN_DEV_HOME moves it) and runs it. `dev` does the rest.
# Security path: this script decides which code a person runs.
set -eu

source=https://raw.githubusercontent.com/kelta-io/kn-dev

fail() {
  printf '\n%s\n%s\n' "$1" "$2" >&2
  exit 1
}

fetch() { # <path> <file>
  curl --fail --silent --show-error --proto '=https' --max-redirs 0 --max-time 60 -o "$2" "$source/$1"
}

digest() { # <image>
  sed -n "s/^  $1: *{ *digest: \(sha256:[0-9a-f]\{64\}\),.*/\1/p" "$new/distribution.yaml"
}

# Everything is in one function, called on the last line: a download that stops halfway runs nothing.
main() {
  command -v curl >/dev/null 2>&1 || fail 'curl is not installed.' 'Install it and run the command again.'
  command -v bash >/dev/null 2>&1 || fail 'bash is not installed.' 'Install it and run the command again.'
  home=${KN_DEV_HOME:-${HOME:?}/.kelta-next}
  mkdir -p "$home"
  new=$(mktemp -d "$home/.new.XXXXXX")
  trap 'rm -rf "$new"' EXIT
  trap 'exit 1' HUP INT TERM

  fetch main/distribution.yaml "$new/distribution.yaml" \
    || fail 'The newest version could not be read from GitHub.' 'Check the internet connection and run the command again.'
  commit=$(sed -n 's/^platform: *{ *commit: \([0-9a-f]\{40\}\).*/\1/p' "$new/distribution.yaml")
  kn=$(digest kn)
  shell=$(digest kn-shell)
  [ -n "$commit" ] && [ -n "$kn" ] && [ -n "$shell" ] \
    || fail 'The newest version could not be read.' 'This is a fault of Kelta Next: https://github.com/kelta-io/kn-dev/issues'
  fetch "$commit/dev" "$new/dev" \
    || fail "Version $commit could not be fetched from GitHub." 'Check the internet connection and run the command again.'
  printf 'commit=%s\nkn=%s\nshell=%s\n' "$commit" "$kn" "$shell" > "$new/version"
  chmod 0755 "$new/dev"
  mv -f "$new/dev" "$home/dev"
  mv -f "$new/version" "$home/version"
  rm -rf "$new"
  trap - EXIT
  exec bash "$home/dev" "$@" < /dev/null
}

main "$@"
