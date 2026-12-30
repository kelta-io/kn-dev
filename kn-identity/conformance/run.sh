#!/usr/bin/env bash
# Runs the OpenID Foundation conformance suite against one tenant issuer of kn-identity (spec
# p1/09a Q2, p1/09b Q17): the Basic OP plan (discovery, static clients), the RP-Initiated Logout
# OP plan (code flow, static clients) and the Config OP plan. Gate: the basic and logout plans
# have no FAILURE condition and no WARNING condition but those accepted-warnings.json accepts by
# name (REVIEW passes, a SKIPPED module must be in expected-skips.json), and every config module
# PASSED (summarize.py).
#
#   conformance/run.sh <kn-identity-conformance binary> <output dir>
#
# Everything runs as containers on one throwaway Docker network: Postgres (the role contract of
# spec p1/02), NATS, the suite (mongo, server, nginx), the harness (the binary in a distroless
# container: migrate, bootstrap, seed-clients, client-secret, then serve behind its TLS test
# edge) and the suite's runner. The caller only needs docker, git, openssl and python3, and
# reaches nothing on the network: the CI runner's pod shares its node's Docker daemon, which
# cannot see the pod's files or ports, so files go in and out with `docker cp` and nothing is
# bind-mounted or published.
#
# Every secret (database password, hash key, admin password, client secrets) is made here or by
# the harness for this run only, goes to containers through 0600 env files or `docker cp`, is
# masked in GitHub Actions, and is scrubbed from every file written to the output dir. The
# output dir gets the summaries, the runner's logs and the harness's logs; the suite's own
# export (full HTTP exchanges) is not kept. Every container and the network carry an expiry
# label: this script removes them on exit, and removes any expired leftovers of an earlier run
# before it starts.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=conformance/pins.env
. "$here/pins.env"

[ $# -eq 2 ] || { echo "usage: $0 <kn-identity-conformance binary> <output dir>" >&2; exit 2; }
bin=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
[ -x "$bin" ] || { echo "not an executable: $bin" >&2; exit 2; }

# The names the containers know each other by (RFC 2606 .test: never real hosts), the tenant and
# its admin. clients.json's redirect and post-logout URIs use the suite's host; plan-config.json
# the issuer.
SUITE_HOST=suite.conformance.test
OP_HOST=op.conformance.test
SLUG=conformance
ADMIN_EMAIL=admin@example.test
ISSUER_BASE="https://$OP_HOST:8443"
ISSUER="$ISSUER_BASE/$SLUG"
SUITE="https://$SUITE_HOST:8443"
BASIC_PLAN='oidcc-basic-certification-test-plan[server_metadata=discovery][client_registration=static_client]'
LOGOUT_PLAN='oidcc-rp-initiated-logout-certification-test-plan[response_type=code][client_registration=static_client]'
CONFIG_PLAN='oidcc-config-certification-test-plan'
LABEL=kn-identity-conformance.expires
LIFETIME_SECONDS=7200

rand_hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }
rand_b64url() { head -c "$1" /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n'; }
mask() { if [ "${GITHUB_ACTIONS:-}" = true ]; then echo "::add-mask::$1"; fi; }
step() { echo "== $*"; }

# Expired leftovers of an earlier run (a job that died before its cleanup).
now=$(date +%s)
docker ps -a --filter "label=$LABEL" --format "{{.ID}} {{.Label \"$LABEL\"}}" \
  | while read -r cid expires; do
      [ "$expires" -lt "$now" ] && docker rm -f "$cid" > /dev/null 2>&1 || true
    done
docker network ls --filter "label=$LABEL" --format "{{.ID}} {{.Label \"$LABEL\"}}" \
  | while read -r nid expires; do
      [ "$expires" -lt "$now" ] && docker network rm "$nid" > /dev/null 2>&1 || true
    done

id="kn-oidf-$(rand_hex 6)"
expires=$((now + LIFETIME_SECONDS))
work=$(mktemp -d)
chmod 700 "$work"
secrets=()

scrub() { # scrub <file>...: replaces every secret of this run, and each client's Basic credential
  python3 -I - "$work/scrub.json" "$@" <<'PY'
import json, sys
values = json.load(open(sys.argv[1]))
for path in sys.argv[2:]:
    with open(path, encoding="utf-8", errors="replace") as f:
        text = f.read()
    for value in values:
        text = text.replace(value, "[redacted]")
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)
PY
}

save_scrub_list() {
  python3 -I - "$work/scrub.json" ${secrets[@]+"${secrets[@]}"} <<'PY'
import json, sys
out, values = sys.argv[1], [v for v in sys.argv[2:] if v]
json.dump(values, open(out, "w"))
PY
}

cleanup() {
  status=$?
  set +e
  if docker inspect "$id-op" > /dev/null 2>&1; then
    docker cp "$id-op:/tmp/kn.log" "$out/op-serve.log" > /dev/null 2>&1
  fi
  if [ ${#secrets[@]} -gt 0 ] && [ -f "$work/scrub.json" ]; then
    for f in "$out"/*.log "$out"/*.json; do [ -f "$f" ] && scrub "$f"; done
  fi
  docker ps -aq --filter "label=$LABEL" --filter "name=^$id-" | xargs -r docker rm -f > /dev/null 2>&1
  docker network rm "$id" > /dev/null 2>&1
  rm -rf "$work"
  echo "Removed $id."
  exit "$status"
}
trap cleanup EXIT

run_bg() { # run_bg <name> <docker run args>...: a labelled container on the network
  local name=$1; shift
  docker run -d --name "$id-$name" --network "$id" --label "$LABEL=$expires" "$@" > /dev/null
}

wait_for() { # wait_for <seconds> <description> <command>...
  local seconds=$1 what=$2; shift 2
  local deadline=$(( $(date +%s) + seconds ))
  until "$@" > /dev/null 2>&1; do
    if [ "$(date +%s)" -ge "$deadline" ]; then
      echo "::error::$what did not become ready in ${seconds}s" >&2
      return 1
    fi
    sleep 1
  done
}

# --- Secrets of this run ---------------------------------------------------------------------
db_password=$(rand_hex 16)
hash_key=$(rand_b64url 32)
admin_password=$(rand_hex 20)
# kn bootstrap flags admin_password (spec p1/09b R14); the first sign-in replaces it with this one.
admin_new_password=$(rand_hex 20)
for v in "$db_password" "$hash_key" "$admin_password" "$admin_new_password"; do
  mask "$v"; secrets+=("$v")
done
save_scrub_list

step "network $id"
docker network create --label "$LABEL=$expires" "$id" > /dev/null

# --- Postgres and NATS (the org CI template's images and settings) ---------------------------
step "postgres and nats"
umask 077
printf 'POSTGRES_PASSWORD=%s\n' "$(rand_hex 16)" > "$work/pg.env"
run_bg pg --network-alias postgres --env-file "$work/pg.env" \
  -e POSTGRES_INITDB_ARGS="--encoding=UTF8 --locale=C" --tmpfs /var/lib/postgresql/data \
  "$POSTGRES_IMAGE" -c fsync=off -c synchronous_commit=off -c full_page_writes=off
run_bg nats --network-alias nats --tmpfs /data "$NATS_IMAGE" \
  --jetstream --store_dir /data --http_port 8222
pg_ready() {
  docker logs "$id-pg" 2>&1 | grep -q "PostgreSQL init process complete" \
    && docker exec "$id-pg" pg_isready -U postgres -h 127.0.0.1 -q
}
wait_for 90 PostgreSQL pg_ready
# The role contract of spec p1/02 (kn-dev compose/postgres/10-kelta-next.sh), the password on
# stdin only.
printf "CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE ROLE kn_org_root NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB;
CREATE ROLE kn_app LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB PASSWORD '%s';
GRANT kn_platform TO kn_app;
GRANT kn_org_root TO kn_app;
CREATE DATABASE kelta_next OWNER kn_platform TEMPLATE template0 ENCODING 'UTF8' LC_COLLATE 'C' LC_CTYPE 'C';
" "$db_password" | docker exec -i "$id-pg" psql --no-psqlrc -v ON_ERROR_STOP=1 -U postgres -h 127.0.0.1 -q
wait_for 60 NATS docker exec "$id-nats" wget -q -T 2 -O /dev/null 'http://127.0.0.1:8222/healthz?js-enabled-only=true'

# --- The suite (its release's images; mongo as its compose file) -----------------------------
step "suite $SUITE_RELEASE"
run_bg mongodb --network-alias mongodb --tmpfs /data/db "$MONGO_IMAGE"
run_bg server --network-alias server \
  -e BASE_URL="$SUITE" -e BASE_MTLS_URL="https://$SUITE_HOST:8444" -e MONGODB_HOST=mongodb \
  -e SPRING_PROFILES_ACTIVE=dev \
  -e OIDC_GOOGLE_CLIENTID=unused -e OIDC_GOOGLE_SECRET=unused \
  -e OIDC_GITLAB_CLIENTID=unused -e OIDC_GITLAB_SECRET=unused \
  "$SUITE_SERVER_IMAGE"
# The suite's browser (inside the server) follows redirects to its own callbacks on this name.
run_bg nginx --network-alias "$SUITE_HOST" "$SUITE_NGINX_IMAGE"

# --- The harness ---------------------------------------------------------------------------
step "harness: migrate, bootstrap, seed-clients, client-secret"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1 \
  -keyout "$work/tls.key" -out "$work/tls.crt" -subj "/CN=$OP_HOST" \
  -addext "subjectAltName=DNS:$OP_HOST" 2> /dev/null
# Each command gets only the values it reads, as kn-dev's compose file gives `kn migrate`,
# `kn bootstrap` and `kn serve` theirs: kn_config refuses a KN_ variable it does not know.
cat > "$work/op.env" <<EOF
DATABASE_URL=postgres://kn_app@postgres:5432/kelta_next
DATABASE_PASSWORD=$db_password
NATS_URL=nats://nats:4222
EOF
cat > "$work/bootstrap.env" <<EOF
KELTA_AUTH_ISSUER_URI=$ISSUER_BASE
KN_BOOTSTRAP_TENANT_SLUG=$SLUG
KN_BOOTSTRAP_TENANT_NAME=Conformance
KN_BOOTSTRAP_ADMIN_EMAIL=$ADMIN_EMAIL
KELTA_BOOTSTRAP_ADMIN_PASSWORD=$admin_password
EOF
printf 'KN_IDENTITY_HASH_KEY=%s\n' "$hash_key" > "$work/secret.env"
printf 'KELTA_AUTH_ISSUER_URI=%s\nKN_IDENTITY_HASH_KEY=%s\n' "$ISSUER_BASE" "$hash_key" > "$work/serve.env"
docker create --name "$id-op" --network "$id" --network-alias "$OP_HOST" --label "$LABEL=$expires" \
  --env-file "$work/op.env" --entrypoint sleep "$OP_IMAGE" "$LIFETIME_SECONDS" > /dev/null
mkdir "$work/op"
cp "$bin" "$work/op/kn-identity-conformance"
cp "$here/clients.json" "$work/tls.crt" "$work/tls.key" "$work/op/"
docker cp "$work/op" "$id-op:/op" > /dev/null
docker start "$id-op" > /dev/null
job() { # job <docker exec args>...: one harness command, its output appended to op-jobs.log
  if ! docker exec "$@" >> "$out/op-jobs.log" 2>&1; then
    scrub "$out/op-jobs.log"
    tail -n 40 "$out/op-jobs.log" >&2
    echo "::error::a harness command failed: ${*: -3}" >&2
    exit 1
  fi
}
job "$id-op" /op/kn-identity-conformance migrate
job --env-file "$work/bootstrap.env" "$id-op" /op/kn-identity-conformance bootstrap
job "$id-op" /op/kn-identity-conformance seed-clients /op/clients.json
job "$id-op" mkdir -m 700 /op/secrets
for c in conformance-1 conformance-2; do
  job --env-file "$work/secret.env" "$id-op" /op/kn-identity-conformance client-secret "$c" --out "/op/secrets/$c"
done
client1=$(docker exec "$id-op" cat /op/secrets/conformance-1)
client2=$(docker exec "$id-op" cat /op/secrets/conformance-2)
for v in "$client1" "$client2"; do mask "$v"; secrets+=("$v"); done
for pair in "conformance-1:$client1" "conformance-2:$client2"; do
  b=$(printf '%s' "$pair" | base64 | tr -d '\n'); mask "$b"; secrets+=("$b")
done
save_scrub_list

step "harness: serve on $ISSUER_BASE"
docker exec -d --env-file "$work/serve.env" "$id-op" sh -c \
  'exec /op/kn-identity-conformance serve --tls-cert /op/tls.crt --tls-key /op/tls.key > /tmp/kn.log 2>&1'

# --- The runner ------------------------------------------------------------------------------
step "runner (suite scripts at $SUITE_COMMIT)"
git -c init.defaultBranch=main init -q "$work/suite"
git -C "$work/suite" fetch -q --depth 1 --filter=blob:none "$SUITE_GIT" "$SUITE_COMMIT"
git -C "$work/suite" -c advice.detachedHead=false checkout -q FETCH_HEAD -- scripts
[ "$(git -C "$work/suite" rev-parse FETCH_HEAD)" = "$SUITE_COMMIT" ]
docker create --name "$id-runner" --network "$id" --label "$LABEL=$expires" \
  -e CONFORMANCE_SERVER="$SUITE/" -e CONFORMANCE_SERVER_MTLS="https://$SUITE_HOST:8444/" \
  -e CONFORMANCE_DEV_MODE=1 -w /scripts --entrypoint sleep "$RUNNER_IMAGE" "$LIFETIME_SECONDS" > /dev/null
docker cp "$work/suite/scripts/." "$id-runner:/scripts" > /dev/null
docker start "$id-runner" > /dev/null
docker exec "$id-runner" mkdir -p /cfg /export
for f in "$here/expected-skips.json" "$here/accepted-warnings.json" "$here/summarize.py" "$here/first_sign_in.py"; do
  docker cp "$f" "$id-runner:/cfg/" > /dev/null
done
# shellcheck disable=SC2086 # RUNNER_PACKAGES is a list
timeout 300 docker exec "$id-runner" pip install --no-cache-dir --disable-pip-version-check -q $RUNNER_PACKAGES

probe() { # probe <url>: 2xx or 3xx from inside the runner (self-signed certificates)
  docker exec "$id-runner" python3 -c '
import ssl, sys, urllib.request
ctx = ssl.create_default_context(); ctx.check_hostname = False; ctx.verify_mode = ssl.CERT_NONE
class Keep(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(urllib.request.HTTPSHandler(context=ctx), Keep)
try:
    opener.open(sys.argv[1], timeout=5)
except urllib.error.HTTPError as e:
    sys.exit(0 if 300 <= e.code < 400 else 1)
' "$1"
}
wait_for 180 "the suite" probe "$SUITE/api/runner/available"
wait_for 120 "kn-identity's discovery" probe "$ISSUER/.well-known/openid-configuration"

# --- The bootstrap admin's first sign-in -----------------------------------------------------
# kn bootstrap flags its password (force_change, spec p1/09b R14), so the first sign-in shows
# the change form instead of finishing at the client. first_sign_in.py does that sign-in once,
# from the runner, and sets admin_new_password; the plans' browser signs in with it. The
# passwords reach the runner only through a 0600 env file.
step "first sign-in: the bootstrap admin replaces the bootstrap password"
printf 'FIRST_PASSWORD=%s\nNEW_PASSWORD=%s\n' "$admin_password" "$admin_new_password" > "$work/first.env"
set +e
timeout 120 docker exec --env-file "$work/first.env" "$id-runner" python3 -I /cfg/first_sign_in.py \
  "$ISSUER" conformance-1 "$SUITE/test/a/kn-identity/callback" "$ADMIN_EMAIL" >> "$out/first-sign-in.log" 2>&1
first_status=$?
set -e
rm -f "$work/first.env"
case $first_status in
  0) signin_password=$admin_new_password ;;
  3) signin_password=$admin_password ;;
  *)
    scrub "$out/first-sign-in.log"
    cat "$out/first-sign-in.log" >&2
    echo "::error::the bootstrap admin's first sign-in failed" >&2
    exit 1
    ;;
esac

# The plans' configuration: the suite's template with this run's values, only in the runner.
python3 -I - "$here/plan-config.json" "$work/plan.json" "$ISSUER" "$ADMIN_EMAIL" \
  "$signin_password" "$client1" "$client2" <<'PY'
import json, sys
template, out, issuer, email, password, c1, c2 = sys.argv[1:8]
text = open(template).read()
for k, v in (("@ISSUER@", issuer), ("@ADMIN_EMAIL@", email), ("@ADMIN_PASSWORD@", password),
             ("@CLIENT_1_SECRET@", c1), ("@CLIENT_2_SECRET@", c2)):
    text = text.replace(k, v)
assert "@" not in text.replace(email, ""), "a placeholder is left"
json.loads(text)
open(out, "w").write(text)
PY
docker cp "$work/plan.json" "$id-runner:/cfg/" > /dev/null
rm -f "$work/plan.json"

# --- The plans -------------------------------------------------------------------------------
gate=0
run_plan() { # run_plan <kind> <plan>
  local kind=$1 plan=$2 plan_id
  step "plan $kind"
  set +e
  timeout 1500 docker exec "$id-runner" python3 run-test-plan.py --export-dir "/export/$kind" --verbose \
    --expected-skips-file /cfg/expected-skips.json "$plan" /cfg/plan.json > "$out/$kind-run.log" 2>&1
  echo "runner exit status: $?" >> "$out/$kind-run.log"
  set -e
  plan_id=$(sed -n 's/.*Created test plan, new id: \([A-Za-z0-9]*\).*/\1/p' "$out/$kind-run.log" | head -1)
  if [ -z "$plan_id" ]; then
    echo "::error::the $kind plan did not start; see $kind-run.log" >&2
    gate=1
    return
  fi
  if ! timeout 300 docker exec "$id-runner" python3 /cfg/summarize.py "$SUITE/api" "$plan_id" "$kind" \
      /cfg/expected-skips.json /cfg/accepted-warnings.json "/export/$kind-summary.json"; then
    gate=1
  fi
  docker cp "$id-runner:/export/$kind-summary.json" "$out/$kind-summary.json" > /dev/null 2>&1 || gate=1
}
run_plan basic "$BASIC_PLAN"
run_plan logout "$LOGOUT_PLAN"
run_plan config "$CONFIG_PLAN"

if [ "$gate" -ne 0 ]; then
  echo "::error::OpenID conformance failed; see the summaries in $out" >&2
  exit 1
fi
echo "OpenID conformance passed."
