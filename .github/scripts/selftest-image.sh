#!/usr/bin/env bash
# Self-test of rust-ci.yml's Image job (spec p1/12, P3 and D4). Extracts two step scripts and runs
# them against fixtures:
#   - "plan": the image name and the tags each event pushes (image-name, image-push);
#   - "build": the deploy keys reach the Dockerfile, each under its repo's name and all of them as
#     the default agent; an id nobody forwarded is no mount, and a build without keys still runs;
#     image-context names the build context while the Dockerfile stays working-directory's.
# Usage: selftest-image.sh <yq command...>   (e.g. "docker run -i --rm mikefarah/yq:4.54.1")
# The build cases need Docker with BuildKit, ssh-agent and ssh-keygen.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
workflow="$here/../workflows/rust-ci.yml"
yq=("$@")
[ ${#yq[@]} -gt 0 ] || yq=(yq)

# The BuildKit frontend and base image of the fixture Dockerfiles: kn/Dockerfile's busybox.
BUSYBOX=busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478

plan=$("${yq[@]}" '.jobs.image.steps[] | select(.id == "plan") | .run' < "$workflow")
build=$("${yq[@]}" '.jobs.image.steps[] | select(.id == "build") | .run' < "$workflow")
[ -n "$plan" ] || { echo "FAIL could not extract the plan step"; exit 1; }
[ -n "$build" ] || { echo "FAIL could not extract the build step"; exit 1; }

work=$(mktemp -d)
agents=()
images=()
cleanup() {
  local pid image
  for pid in ${agents[@]+"${agents[@]}"}; do kill "$pid" 2> /dev/null || true; done
  for image in ${images[@]+"${images[@]}"}; do docker rmi -f "$image" > /dev/null 2>&1 || true; done
  rm -rf "$work"
}
trap cleanup EXIT

failures=0
report() {
  if [ "$2" = "$3" ]; then
    echo "PASS $1"
  else
    echo "FAIL $1 (expected '$2', got '$3')"
    failures=$((failures + 1))
  fi
}

# plan_case <name> <expected "image|tags" or "error"> <VAR=value>...
# Defaults: a v1.2.3 tag push of kelta-io/kn-core with image-push tags and no image-name.
plan_case() {
  local name=$1 expected=$2 out actual
  shift 2
  out=$(mktemp "$work/out.XXXXXX")
  if env -i PATH="$PATH" GITHUB_OUTPUT="$out" \
      IMAGE_NAME="" IMAGE_PUSH=tags OWNER=kelta-io REPOSITORY=kelta-io/kn-core \
      EVENT=push REF_TYPE=tag REF_NAME=v1.2.3 SHA=0123abc "$@" \
      bash -c "$plan" > /dev/null 2>&1; then
    actual="$(sed -n 's/^image=//p' "$out")|$(sed -n 's/^tags=//p' "$out")"
  else
    actual=error
  fi
  report "plan: $name" "$expected" "$actual"
}

plan_case "a v* tag pushes the version and the commit" \
  "ghcr.io/kelta-io/kn-core|1.2.3 0123abc"
plan_case "a push to main pushes nothing by default" \
  "ghcr.io/kelta-io/kn-core|" REF_TYPE=branch REF_NAME=main
plan_case "a pull request pushes nothing" \
  "ghcr.io/kelta-io/kn-core|" EVENT=pull_request REF_TYPE=branch REF_NAME=7/merge
plan_case "a tag without v pushes nothing" \
  "ghcr.io/kelta-io/kn-core|" REF_NAME=1.2.3
plan_case "a tag that makes no image tag fails" \
  error REF_NAME=v1.2.3+build
plan_case "image-push main: a push to main pushes the commit" \
  "ghcr.io/kelta-io/kn|0123abc" IMAGE_PUSH=main IMAGE_NAME=kn REPOSITORY=kelta-io/kn-dev REF_TYPE=branch REF_NAME=main
plan_case "image-push main: a v* tag pushes nothing" \
  "ghcr.io/kelta-io/kn|" IMAGE_PUSH=main IMAGE_NAME=kn REPOSITORY=kelta-io/kn-dev
plan_case "image-push main: another branch pushes nothing" \
  "ghcr.io/kelta-io/kn|" IMAGE_PUSH=main IMAGE_NAME=kn REPOSITORY=kelta-io/kn-dev REF_TYPE=branch REF_NAME=feature/x
plan_case "image-push main: a pull request pushes nothing" \
  "ghcr.io/kelta-io/kn|" IMAGE_PUSH=main IMAGE_NAME=kn REPOSITORY=kelta-io/kn-dev EVENT=pull_request REF_TYPE=branch REF_NAME=main
plan_case "the owner is lower-cased" \
  "ghcr.io/kelta-io/kn-core|1.2.3 0123abc" OWNER=Kelta-IO REPOSITORY=Kelta-IO/kn-core
plan_case "an unknown image-push fails" \
  error IMAGE_PUSH=always
plan_case "an image-name that is no package name fails" \
  error IMAGE_NAME=Kn_Core

# build_case <name> <expected pass|fail> <with keys: yes|no> <Dockerfile RUN script>
build_case() {
  local name=$1 expected=$2 with_keys=$3 check=$4 dir out keys="" actual repo
  dir=$(mktemp -d "$work/ctx.XXXXXX")
  out=$(mktemp "$work/out.XXXXXX")
  if [ "$with_keys" = yes ]; then
    for repo in kn-a kn-b; do
      ssh-keygen -q -t ed25519 -N "" -C "selftest $repo" -f "$work/$repo-$(basename "$dir")"
      printf '%s\n' "$repo"
      cat "$work/$repo-$(basename "$dir")"
    done > "$dir.keys"
    keys=$(cat "$dir.keys")
  fi
  # The default agent first: BuildKit sets SSH_AUTH_SOCK from the first ssh mount.
  cat > "$dir/Dockerfile" <<DOCKERFILE
# syntax=docker/dockerfile:1
FROM $BUSYBOX
RUN --mount=type=ssh,required=false \\
    --mount=type=ssh,id=kn-a,target=/run/kn-ssh/kn-a,required=false \\
    --mount=type=ssh,id=kn-b,target=/run/kn-ssh/kn-b,required=false \\
    --mount=type=ssh,id=kn-c,target=/run/kn-ssh/kn-c,required=false \\
    set -e; $check
DOCKERFILE
  if (cd "$dir" && env GITHUB_OUTPUT="$out" KN_DEPLOY_KEYS="$keys" SOURCE=selftest SHA=0123abc \
        bash -c "$build") > "$dir.log" 2>&1; then
    actual=pass
  else
    actual=fail
  fi
  local pid image
  pid=$(sed -n 's/^agent=//p' "$out")
  image=$(sed -n 's/^tag=//p' "$out")
  [ -z "$pid" ] || agents+=("$pid")
  [ -z "$image" ] || images+=("$image")
  [ "$actual" = "$expected" ] || sed 's/^/    /' "$dir.log"
  report "build: $name" "$expected" "$actual"
}

build_case "each key reaches the build under its repo's name" pass yes \
  'test -S /run/kn-ssh/kn-a; test -S /run/kn-ssh/kn-b'
build_case "the default agent reaches the build" pass yes \
  'test -S "$SSH_AUTH_SOCK"'
build_case "an id nobody forwarded is no mount, and the build goes on" pass yes \
  'test ! -e /run/kn-ssh/kn-c'
build_case "without keys nothing is mounted, and the build goes on" pass no \
  'test ! -e /run/kn-ssh/kn-a; test ! -e /run/kn-ssh/kn-b'
build_case "a failing Dockerfile fails the step" fail no \
  'false'

# image-context (spec p4/10 C2): the Dockerfile is working-directory's, the context the one named.
context_case() {
  local name=$1 expected=$2 context=$3 root out actual image
  root=$(mktemp -d "$work/ws.XXXXXX")
  out=$(mktemp "$work/out.XXXXXX")
  mkdir -p "$root/crates/one"
  echo workspace > "$root/Cargo.toml"
  cat > "$root/crates/one/Dockerfile" <<DOCKERFILE
# syntax=docker/dockerfile:1
FROM $BUSYBOX
COPY Cargo.toml /ws/Cargo.toml
RUN grep -q workspace /ws/Cargo.toml
DOCKERFILE
  if (cd "$root/crates/one" && env GITHUB_OUTPUT="$out" KN_DEPLOY_KEYS="" SOURCE=selftest SHA=0123abc \
        CONTEXT="$context" bash -c "$build") > "$root.log" 2>&1; then
    actual=pass
  else
    actual=fail
  fi
  image=$(sed -n 's/^tag=//p' "$out")
  [ -z "$image" ] || images+=("$image")
  [ "$actual" = "$expected" ] || sed 's/^/    /' "$root.log"
  report "build: $name" "$expected" "$actual"
}
context_case "image-context ../.. builds a crate's Dockerfile with the workspace as context" pass ../..
context_case "the default context is working-directory" fail ""

exit $((failures > 0))
