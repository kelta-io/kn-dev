#!/usr/bin/env bash
# Runs the P2/14 fault case against two explicit Core/Edge paths. No image build or private
# inspect dump: auxiliaries use the candidate digest, project network, bootstrap and signing
# key of the declarative split gate stack. Existing baseline routing is untouched.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
[[ "${1:-}" == -- ]] || { echo 'usage: runtime-faults.sh -- <command> [arguments...]' >&2; exit 2; }
shift
(($#)) || exit 2
# List discovery must have no runtime side effects.
for arg in "$@"; do
  if [[ "$arg" == --list ]]; then exec "$@"; fi
done
: "${AUTHZ_TOPOLOGY:?}" "${COMPOSE:?}" "${AUTHZ_TENANT:?}" "${ALLOW_MUTATION:?}"
[[ "$AUTHZ_TOPOLOGY" == split || "$AUTHZ_TOPOLOGY" == all-in-one ]] || { echo 'authz-fault: topology must be split or all-in-one' >&2; exit 2; }
[[ "$ALLOW_MUTATION" == 1 ]] || { echo 'authz-fault: requires ALLOW_MUTATION=1' >&2; exit 2; }
read -r -a base <<<"$COMPOSE"
compose=("${base[@]}")
stack_root="$ROOT"
for ((index=0; index<${#base[@]}; index++)); do
  if [[ "${base[index]}" == --project-directory ]]; then stack_root="${base[index+1]}"; fi
done
aux=()
cleanup() {
  local rc=$? failed=0
  # bash 3.2 (macOS) ends with 0 when an unset variable stops a script that has an EXIT trap.
  if ((rc == 0)) && [[ -z "${FINISHED:-}" ]]; then rc=1; fi
  trap - EXIT
  if [[ -n "${broker:-}" ]]; then timeout -k 5 30 docker start "$broker" >/dev/null 2>&1 || failed=1; fi
  if ((${#aux[@]})); then
    timeout -k 5 30 "${compose[@]}" rm --stop --force ${aux[@]+"${aux[@]}"} >/dev/null 2>&1 || failed=1
  fi
  if ((failed)); then
    echo 'authz-fault: cleanup failed; the run cannot pass' >&2
    if ((rc == 0)); then rc=1; fi
  fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
containers() { "${base[@]}" ps --format '{{.Name}}' "$1" | sort -V; }
image_meta() {
  if ! docker image inspect --format '{{json .Id}} {{json .RepoDigests}} {{json (index .Config.Labels "org.opencontainers.image.source")}} {{json (index .Config.Labels "org.opencontainers.image.revision")}}' "$1" \
    | jq -sce --arg expected "${2:-}" '{imageId:.[0], digests:.[1], source:.[2], revision:.[3]} | select((.source | type) == "string" and (.source | length) > 0 and ($expected == "" or .source == $expected) and (.revision | test("^[0-9a-f]{40}$")))'; then
    echo 'authz-fault: candidate source/revision labels missing or mismatched' >&2
    return 1
  fi
}
cores=()
while IFS= read -r name; do cores+=("$name"); done < <(containers "$([[ "$AUTHZ_TOPOLOGY" == split ]] && echo kn-core || echo kn)")
((${#cores[@]} >= 2)) || { echo 'authz-fault: needs two live Core replicas' >&2; exit 1; }
if [[ "$AUTHZ_TOPOLOGY" == split ]]; then core_ref="${KN_CORE_IMAGE:?candidate Core digest required}"; else core_ref="${KN_IMAGE:?candidate kn digest required}"; fi
[[ "$core_ref" == *@sha256:* ]] || { echo 'authz-fault: Core images require candidate digest pins' >&2; exit 1; }
expected_core="$(docker image inspect --format '{{.Id}}' "$core_ref")"
# Every platform image is built from the kn-dev monorepo (spec ops/monorepo D8).
image_source=https://github.com/kelta-io/kn-dev
image_meta "$core_ref" "$image_source" >/dev/null
for name in ${cores[@]+"${cores[@]}"}; do
  [[ "$(docker inspect --format '{{.Image}}' "$name")" == "$expected_core" ]] || { echo 'authz-fault: Core image differs from candidate' >&2; exit 1; }
done
if [[ "$AUTHZ_TOPOLOGY" == split ]]; then
  : "${KN_EDGE_IMAGE:?candidate Edge digest required}"
  [[ "$KN_EDGE_IMAGE" == *@sha256:* ]] || { echo 'authz-fault: auxiliary images require candidate digest pins' >&2; exit 1; }
  expected_edge="$(docker image inspect --format '{{.Id}}' "$KN_EDGE_IMAGE")"
  image_meta "$KN_EDGE_IMAGE" "$image_source" >/dev/null
  export KN_AUTHZ_CORE_A_URL="http://${cores[0]}:8080" KN_AUTHZ_CORE_B_URL="http://${cores[1]}:8080"
  compose+=( -f "$stack_root/compose/overlays/split.authz-faults.yaml" --profile authz-faults )
  aux=(kn-authz-edge-a kn-authz-edge-b)
  timeout -k 5 120 "${compose[@]}" up --no-build --detach --wait --wait-timeout 120 ${aux[@]+"${aux[@]}"} >&2
  edges=()
  while IFS= read -r name; do edges+=("$name"); done < <(for name in ${aux[@]+"${aux[@]}"}; do "${compose[@]}" ps --format '{{.Name}}' "$name"; done)
  for name in ${edges[@]+"${edges[@]}"}; do
    [[ "$(docker inspect --format '{{.Image}}' "$name")" == "$expected_edge" ]] || { echo 'authz-fault: auxiliary image differs from candidate' >&2; exit 1; }
  done
else
  edges=("${cores[0]}" "${cores[1]}")
fi
((${#edges[@]} == 2)) || { echo 'authz-fault: needs two paired Edge paths' >&2; exit 1; }
# Retain only public graph fields; never retain inspect Config.Env or mount source paths.
graph='[]'
for name in ${cores[@]+"${cores[@]}"} ${edges[@]+"${edges[@]}"}; do
  id="$(docker inspect --format '{{.Id}}' "$name")"
  image="$(docker inspect --format '{{.Image}}' "$name")"
  meta="$(image_meta "$image")"
  graph="$(jq -cn --argjson graph "$graph" --argjson meta "$meta" --arg name "$name" --arg id "$id" '$graph + [$meta + {container:$name,id:$id}]')"
done
export AUTHZ_RUNTIME_GRAPH="$(jq -cn --arg topology "$AUTHZ_TOPOLOGY" --argjson nodes "$graph" \
  --arg edgeA "${edges[0]}" --arg edgeB "${edges[1]}" --arg coreA "${cores[0]}" --arg coreB "${cores[1]}" \
  '{topology:$topology,nodes:($nodes | unique_by(.id)),paths:[{edge:$edgeA,core:$coreA},{edge:$edgeB,core:$coreB}]}')"
# The auxiliaries answer to their service names: a long project name takes their container names
# past the 63 characters a DNS label may have, and those no longer resolve.
hosts=(${edges[@]+"${edges[@]}"})
if [[ "$AUTHZ_TOPOLOGY" == split ]]; then hosts=(${aux[@]+"${aux[@]}"}); fi
export AUTHZ_REPLICA_URLS="http://${hosts[0]}:8080/$AUTHZ_TENANT,http://${hosts[1]}:8080/$AUTHZ_TENANT"
export AUTHZ_CORE_CONTAINERS="${cores[*]}"
brokers=()
while IFS= read -r name; do brokers+=("$name"); done < <(containers nats)
((${#brokers[@]} == 1)) || { echo 'authz-fault: needs one project NATS broker' >&2; exit 1; }
broker="${brokers[0]}"
export NATS_KILL_CMD="docker stop ${brokers[0]}" NATS_RECOVER_CMD="docker start ${brokers[0]}"
"$@"
FINISHED=1
