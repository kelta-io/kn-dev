#!/bin/sh
# Installs the `kelta` binary a Kelta platform serves (spec p5/19 C24):
#
#   curl -fsSL https://<host>/cli/install.sh | sh -s -- --origin https://<host>
#
# It reads <origin>/cli/manifest.json, downloads this machine's target, checks its SHA-256 against
# <origin>/cli/SHA256SUMS and the manifest, and installs it as $KN_INSTALL_DIR/kelta (default
# ~/.local/bin, mode 0755) through a temporary file in that directory and a rename.
# `http` is allowed only for a loopback origin (localhost, *.localhost, 127.0.0.1, [::1]).
#
# Security path (rule 10): this script decides which bytes a person runs.
set -eu

fail() {
  printf 'kelta install: %s\n' "$1" >&2
  exit 1
}

origin=
while [ $# -gt 0 ]; do
  case $1 in
    --origin) [ $# -ge 2 ] || fail '--origin needs a value'; origin=$2; shift 2 ;;
    --origin=*) origin=${1#--origin=}; shift ;;
    -h | --help)
      echo 'usage: install.sh --origin https://<host>   (KN_INSTALL_DIR moves the install directory)'
      exit 0
      ;;
    *) fail "unknown argument: $1" ;;
  esac
done
[ -n "$origin" ] || fail '--origin https://<host> is required'

# The origin: scheme, host and an optional port; nothing else.
case $origin in
  https://*) scheme=https authority=${origin#https://} ;;
  http://*) scheme=http authority=${origin#http://} ;;
  *) fail "--origin must be https://<host>" ;;
esac
case $authority in
  '' | */* | *'?'* | *'#'* | *@* | *[!A-Za-z0-9.:\[\]-]*) fail "--origin must be only a scheme, a host and a port: $origin" ;;
esac
case $authority in
  '['*) host=${authority%%]*}] ;;
  *) host=${authority%%:*} ;;
esac
host=$(printf '%s' "$host" | tr '[:upper:]' '[:lower:]')
if [ "$scheme" = http ]; then
  case $host in
    localhost | *.localhost | 127.0.0.1 | '[::1]') proto='=http,https' ;;
    *) fail "--origin must be https; http is allowed only on a loopback host" ;;
  esac
else
  proto='=https'
fi

command -v curl > /dev/null 2>&1 || fail 'curl is required'
if command -v sha256sum > /dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum > /dev/null 2>&1; then
  sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
  fail 'sha256sum or shasum is required'
fi

# No redirect is followed: the files come from the origin named, or not at all.
fetch() {
  curl --fail --silent --show-error --proto "$proto" --max-redirs 0 --max-time 600 -o "$2" "$origin$1"
}

case $(uname -s) in
  Linux) os=linux ;;
  Darwin) os=darwin ;;
  *) fail "no kelta build for $(uname -s)" ;;
esac
case $(uname -m) in
  x86_64 | amd64) arch=x64 ;;
  aarch64 | arm64) arch=arm64 ;;
  *) fail "no kelta build for $(uname -m)" ;;
esac
target=$os-$arch

dir=${KN_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}
mkdir -p "$dir"
work=$(mktemp -d)
partial=
cleanup() {
  rm -rf "$work"
  [ -z "$partial" ] || rm -f "$partial"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

fetch /cli/manifest.json "$work/manifest.json" || fail "cannot read $origin/cli/manifest.json"
fetch /cli/SHA256SUMS "$work/SHA256SUMS" || fail "cannot read $origin/cli/SHA256SUMS"

# The manifest is one JSON object written by the image's build; each target's entry is read
# without a JSON tool: `"<target>": {"path": "...", "sha256": "...", "size": N}`.
entry=$(tr -d ' \n\r\t' < "$work/manifest.json" | sed -n "s/.*\"$target\":{\([^}]*\)}.*/\1/p")
[ -n "$entry" ] || fail "$origin serves no kelta build for $target"
path=$(printf '%s' "$entry" | sed -n 's/.*"path":"\([^"]*\)".*/\1/p')
manifest_sha=$(printf '%s' "$entry" | sed -n 's/.*"sha256":"\([0-9a-f]\{64\}\)".*/\1/p')
case $path in
  /cli/releases/*/kelta-"$target") ;;
  *) fail "the manifest's path for $target is not a release file: $path" ;;
esac
case $path in
  *[!A-Za-z0-9./+_-]* | *//* | */./* | */../*) fail "the manifest's path for $target is not a plain path: $path" ;;
esac
sums_sha=$(sed -n "s/^\([0-9a-f]\{64\}\)  kelta-$target\$/\1/p" "$work/SHA256SUMS")
[ -n "$sums_sha" ] || fail "SHA256SUMS names no kelta-$target"
[ "$sums_sha" = "$manifest_sha" ] || fail "SHA256SUMS and the manifest disagree on kelta-$target"

partial=$(mktemp "$dir/.kelta.XXXXXX")
fetch "$path" "$partial" || fail "cannot download $origin$path"
actual=$(sha256 "$partial")
[ "$actual" = "$sums_sha" ] || fail "kelta-$target's SHA-256 is $actual, not $sums_sha; nothing installed"
chmod 0755 "$partial"
mv -f "$partial" "$dir/kelta"
partial=

printf 'kelta installed: %s/kelta (%s)\n' "$dir" "$target"
case :$PATH: in
  *:"$dir":*) ;;
  *) printf 'Add %s to PATH to run kelta.\n' "$dir" ;;
esac
