#!/bin/sh
# install.sh's checks (spec p5/19 test map C24): it installs a served binary after checking its
# digest, refuses a digest mismatch (nothing installed, no temporary file left), an http origin
# off a loopback host and a target the manifest lacks, and accepts a *.localhost origin. A local
# HTTP server serves the files; no container needed.
set -u

here=$(cd "$(dirname "$0")" && pwd)
failures=0
work=$(mktemp -d)
server=
cleanup() {
  [ -z "$server" ] || kill "$server" 2> /dev/null
  rm -rf "$work"
}
trap cleanup EXIT

case $(uname -s)-$(uname -m) in
  Linux-x86_64) target=linux-x64 ;;
  Linux-aarch64) target=linux-arm64 ;;
  Darwin-arm64) target=darwin-arm64 ;;
  *) echo "install.test.sh: no target for this machine"; exit 1 ;;
esac
if command -v sha256sum > /dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d' ' -f1; }
else
  sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
fi

# serve <dir>: the files under <dir>/cli/ for one manifest of this machine's target.
layout() {
  # layout <dir> <binary content> <sums digest or "real"> <manifest target>
  mkdir -p "$1/cli/releases/0.1.0"
  printf '%s' "$2" > "$1/cli/releases/0.1.0/kelta-$target"
  digest=$(sha256 "$1/cli/releases/0.1.0/kelta-$target")
  [ "$3" = real ] || digest=$3
  printf '%s  kelta-%s\n' "$digest" "$target" > "$1/cli/SHA256SUMS"
  printf '{"manifestVersion":1,"version":"0.1.0","commit":"%s","builtAt":"2026-11-15T00:00:00Z","targets":{"%s":{"path":"/cli/releases/0.1.0/kelta-%s","sha256":"%s","size":%s}}}\n' \
    "$(printf 'a%.0s' $(seq 40))" "$4" "$target" "$digest" "${#2}" > "$1/cli/manifest.json"
}

root=$work/root
mkdir -p "$root"
# A static server on a free loopback port; Node is what CI already has.
node -e '
  const http = require("node:http"), fs = require("node:fs"), path = require("node:path");
  const root = process.argv[1];
  const server = http.createServer((req, res) => {
    const file = path.join(root, decodeURIComponent(new URL(req.url, "http://x").pathname));
    fs.readFile(file, (err, body) => { res.statusCode = err ? 404 : 200; res.end(err ? "" : body); });
  });
  server.listen(0, "127.0.0.1", () => fs.writeFileSync(process.argv[2], String(server.address().port)));
' "$root" "$work/port" &
server=$!
for _ in $(seq 100); do
  [ -s "$work/port" ] && break
  sleep 0.1
done
port=$(cat "$work/port")

install() {
  # install <origin> <install dir>
  env -i PATH="$PATH" HOME="$work/home" KN_INSTALL_DIR="$2" sh "$here/install.sh" --origin "$1" 2>&1
}

check() {
  # check <name> <0 when it held>
  if [ "$2" -eq 0 ]; then
    printf 'ok   %s\n' "$1"
  else
    printf 'FAIL %s\n' "$1"
    failures=$((failures + 1))
  fi
}

rm -rf "$root/cli"; layout "$root" 'the binary' real "$target"
out=$(install "http://127.0.0.1:$port" "$work/a")
[ -f "$work/a/kelta" ] && [ "$(cat "$work/a/kelta")" = 'the binary' ] \
  && [ "$(stat -c %a "$work/a/kelta" 2> /dev/null || stat -f %Lp "$work/a/kelta")" = 755 ] \
  && [ "$(ls -A "$work/a")" = kelta ]
check "installs the served binary after checking its digest ($out)" $?

# A curl that resolves *.localhost itself (7.85+) installs; an older one cannot reach the name,
# and then the origin must still pass install.sh's check (the failure is the download's).
out=$(install "http://cli.localhost:$port" "$work/b")
if curl -s -o /dev/null "http://cli.localhost:$port/" 2> /dev/null; then
  [ "$(cat "$work/b/kelta" 2> /dev/null)" = 'the binary' ]
else
  case $out in *'cannot read'*) true ;; *) false ;; esac
fi
check "accepts a *.localhost origin ($out)" $?

rm -rf "$root/cli"; layout "$root" 'tampered bytes' "$(printf '0%.0s' $(seq 64))" "$target"
mkdir -p "$work/c"; printf 'old' > "$work/c/kelta"
out=$(install "http://127.0.0.1:$port" "$work/c")
code=$?
[ "$code" -ne 0 ] && [ "$(cat "$work/c/kelta")" = old ] && [ "$(ls -A "$work/c")" = kelta ]
check "a digest mismatch installs nothing and leaves no temporary file ($out)" $?

rm -rf "$root/cli"; layout "$root" 'the binary' real other-target
out=$(install "http://127.0.0.1:$port" "$work/d")
code=$?
[ "$code" -ne 0 ] && [ ! -e "$work/d/kelta" ] && case $out in *"no kelta build for $target"*) true ;; *) false ;; esac
check "a target the manifest lacks is refused ($out)" $?

out=$(install "http://example.com" "$work/e")
code=$?
[ "$code" -ne 0 ] && [ ! -e "$work/e/kelta" ] && case $out in *'http is allowed only on a loopback host'*) true ;; *) false ;; esac
check "http off a loopback host is refused ($out)" $?

out=$(install "https://user@example.com" "$work/f")
code=$?
[ "$code" -ne 0 ] && case $out in *'only a scheme, a host and a port'*) true ;; *) false ;; esac
check "an origin with userinfo or a path is refused ($out)" $?

if [ "$failures" -ne 0 ]; then
  printf '%s install check(s) failed\n' "$failures"
  exit 1
fi
echo 'install: every check passed'
