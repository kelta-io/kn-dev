# Compose stacks: dev, test, split, phase and gate

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Layout

- **The root holds the two base stacks only**: `compose.yaml` (all-in-one) and
  `compose.split.yaml` (split). Each is the first `-f` file of every stack of its topology.
- **`compose/overlays/`** holds every overlay layered on them: the test and gate overlays
  (`test.yaml`, `gate.yaml`, `split.test.yaml`, `split.gate.yaml`), the phase overlays (`p<n>.yaml`,
  `split.p<n>.yaml`, `p<n>.test.yaml`, `split.p<n>.test.yaml`, `p<n>.gate.yaml`,
  `split.p<n>.gate.yaml`; each declares `x-kn-phase: <n>`), `domains.yaml` (the custom domains
  stand-ins, `x-kn-phase: 9`, below), `ui-runtime.yaml` (the nightly UI runtime stack,
  `scripts/ui-runtime.sh`) and `split.authz-faults.yaml` (`acceptance/authz/runtime-faults.sh`). `scripts/distribution.py stack-files <topology> --phase <n>`
  prints a gate stack's files in order (`OVERLAYS` there names the directory).
- **`compose/*.yaml`** are the fragments an overlay `include`s (infrastructure, the stand-ins), with
  their files in `compose/<name>/`.
- **Paths are written from the repo root.** Compose resolves every relative path of every file
  (`include`, `extends.file`, build contexts, `configs`/`secrets` files) against the project
  directory, the first file's directory, so an overlay in `compose/overlays/` names
  `./compose/keycloak/…` or `compose.split.yaml`, never `../`. An overlay is never the first `-f`
  file; pass `--project-directory <kn-dev>` when the base file is not given by a path in the
  checkout.
  The one exception is a fragment reached by `include`: compose resolves its own relative paths
  against the fragment's directory, so `compose/pebble.yaml`, which `domains.yaml`, `p9.test.yaml`
  and `split.p9.test.yaml` include, names `./pebble/…` (the include path itself is from the root).

## Dev stack (`compose.yaml`)

**`./dev`** (spec ops/dev-quickstart; a bash 3.2 script at the root) starts it on published images,
waits until the admin can sign in, prints the address, username and password, and opens the browser.

- **Commands**: `./dev [--build] [--no-open]`, `stop` (keeps the data), `status`, `logs [service]`,
  `reset [--yes]` (deletes this stack's containers and volumes). Anything else exits `2`.
- **Image** (R4 to R6): the newest first-parent commit from `HEAD` back, 30 at most, whose `kn` and
  `kn-shell` images are on disk or in the registry, asked anonymously. It stops at a commit whose
  `compose.yaml`, `compose/infra.yaml`, `compose/postgres/` or `compose/kn/` differ, since a `kn`
  refuses a variable it does not know. `--build` builds the checkout.
- **Ready** (R8): every service healthy, the tenant's page `200`, and the shell's own authorization
  request on this address accepted (`302`).
- **Project and ports** (R10, R14): the main checkout has the compose project `kelta-next`, a linked
  worktree `kelta-next-<worktree>`. A port is what the caller set (never moved: taken is an error),
  else what this stack had, else the first free one from the default, on both `127.0.0.1` and
  `[::1]`, that no other worktree keeps. They are kept in the git directory's `kn-dev.env`, beside
  the log of the last start, `kn-dev.log`. `./dev env` prints them as exports, for
  `scripts/dev-native.sh`.
- **Without a checkout** (R19 to R24): `scripts/start.sh`, which the website's command pipes to
  `sh`, reads the commit and digests pinned in `distribution.yaml` on `main`, puts that commit's
  `dev` in `~/.kelta-next` (`KN_DEV_HOME`) and runs it; `dev` fetches the four files the stack needs
  from the same commit. Its project is `kelta-next-local`. A new file that `compose.yaml` reads joins
  `stack_files` in `dev`.
- **Tests**: `scripts/test_dev.py` (a fake Docker and registry) and `acceptance/quickstart` (a real
  stack and browser, `nightly.yml`'s `Quick start`).

By hand, `docker compose up --build --wait` runs `kn` on Postgres 15 and NATS. `kn/Dockerfile` builds the
image from this checkout: a static musl binary on distroless, plus busybox's `wget` for the
healthcheck. Every platform input is in the tree (spec ops/monorepo D10), so
`docker build -f kn/Dockerfile -t kn .` from the repo root needs no key or token. `compose.yaml`
still declares the BuildKit secrets `github_token` and `GIT_AUTH_TOKEN` from `GH_TOKEN`: only the
module builds of the Phase 4 stacks (kn-billing's private git context, below) read them, so the
commands below keep `GH_TOKEN=$(gh auth token)` where they build a module.

- **Infrastructure** (`compose/infra.yaml`): `postgres`, `nats` and their volumes, which
  `compose.yaml` and the split stack (below) both `include`, so the two topologies run one
  definition. Its images are `distribution.yaml`'s `infrastructure` (`distribution.py check`).
- **Role init script** (`compose/postgres/10-kelta-next.sh`, the config `kn-postgres-init` of
  `compose/infra.yaml`): on an empty data volume the postgres image runs it once as the superuser. It also creates the `btree_gist` extension in the app database (range keys, spec p2/48 R8). It creates the database and role contract of
  spec p1/02 (kn-core `docs/schema.md`): `kn_platform` (NOLOGIN, BYPASSRLS), the app role
  `kn_app` (LOGIN, NOINHERIT, member of `kn_platform`) and the database `kelta_next` owned by
  `kn_platform`, with collation and ctype `C` (spec p1/08 X10: text sorts byte-wise, as in
  production). A change to it needs `docker compose down -v`. Never create roles in a migration.
- **`nats`**: NATS 2.11 (identity's KV buckets need it, spec p1/09a) with JetStream on the
  `nats-data` volume, healthy once JetStream answers (`/healthz?js-enabled-only=true` on the
  monitor port 8222, not published).
- **`kn-migrate`**: a one-shot service running `kn migrate` with only `DATABASE_URL`,
  `DATABASE_PASSWORD`, `NATS_URL` and the issuer base `KELTA_AUTH_ISSUER_URI` (for the reserved
  tenant slugs): it applies the schema, then provisions the streams (spec
  p1/05, C15), the revocation bucket `KN_REVOCATIONS` and identity's KV buckets
  (`KN_IDENTITY_PENDING`, `_CODES`, `_SESSIONS`, `_TICKETS`). `kn` (serve) depends on it with `condition:
  service_completed_successfully`, so serve never starts against a schema migrate refused, and
  serve itself never migrates or creates a stream. Rerun it with `docker compose run --rm
  kn-migrate`; a second run applies nothing. The operator commands run in a one-off container
  of this service, which has only the database, NATS and issuer values: `docker compose run
  --rm kn-migrate outbox dead list`, `docker compose run --rm kn-migrate streams sync`. They also
  run in the `kn` container (`docker compose exec kn /usr/local/bin/kn outbox dead list`), since its
  kn-identity and kn-edge values are declared variables (`kn::DECLARED_VARS`). `kn bootstrap`
  and `kn identity-client-secret` accept this same declaration set through admin `main_with`
  entry points, so they also run in the `kn` container. Their parsed-Config `run` functions
  retain their existing signatures. Unknown `KN_*` names still exit `78` without logging values.
- **`kn-bootstrap`**: a one-shot `kn bootstrap` after `kn-migrate` (spec p1/09a): the tenant
  `KN_DEV_TENANT_SLUG` (default `dev`), its admin `KN_DEV_ADMIN_EMAIL` with the platform-admin
  grant, and the dev password `KN_DEV_ADMIN_PASSWORD` (at least 15 characters). With
  `KN_BOOTSTRAP_LOCAL_PASSWORD=true` (only here; spec ops/dev-quickstart C1, C2) it is stored
  loopback-only and with no forced change: it signs in at this stack's own address and is a wrong
  password anywhere else, and bootstrap exits `78` under an issuer that is no loopback address.
  `KN_BOOTSTRAP_APP_URL` (C4) is written as `platform.public-base-url`. `kn` depends on it like on
  `kn-migrate`. A rerun changes nothing but that address when the port moved, and
  keeps the credential the admin has. A claim link instead of a password: `kn bootstrap
  --claim-link-out <path>` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` empty (with a password,
  bootstrap writes no link), for an admin without a credential; the link is written only to that
  file in the container (copy it out with `docker compose cp`), never printed. The test stack
  does this (below).
- **`kn`** runs the edge (spec p1/10) on its one published port, `KN_DEV_HTTP_PORT`: clients use
  the shell `http://localhost:8080/<slug>/…`, the issuer `http://localhost:8080/auth/<slug>` and
  the API `http://localhost:8080/<slug>/api/…`. The issuer base has the path `/auth` (an issuer
  base without a path takes its whole host, and no core route would answer there), so a tenant
  slugged `auth` is unreachable. It is healthy once `/actuator/health/readiness` answers 200,
  which needs the schema at head, core's and identity's outbox partitions loaded, the streams,
  `KN_REVOCATIONS` and identity's buckets present, identity's settings loaded from core over the
  loopback listener, and the edge's startup tasks done (its settings, tenants, route table,
  policies, JWKS and revocation view). `stop_grace_period` covers the 30 s shutdown deadline.
- **`kn-shell`** (spec p1/11): the shell's nginx image, built from this checkout
  (`context: .`, `dockerfile: kn-shell/Dockerfile`; `kn-shell/Dockerfile.dockerignore` admits only
  its inputs, and the `@kn/*` packages are the workspace's own), with no token. Its entrypoint writes `/ui/shell/config.json` from the stack's
  `KELTA_AUTH_ISSUER_URI`; it holds no secret and is not published: the edge in `kn` routes `/`,
  `/ui/shell/**` and the `/{slug}/…` pages to it at `KN_SHELL_URL` with the `shell` header
  profile (kn-core's `kn-shell` routes), and answers 502 `UPSTREAM_UNAVAILABLE` while it is down.
- **The stack origin** (spec p1/11 X4): the shipped seed lists only `http://localhost:5173` (Vite)
  in the SPA client `kelta-platform`'s redirect URIs and in `identity.cors.allowed-origins`. The
  platform's own address needs no entry (spec ops/dev-quickstart C3): kn-identity accepts
  `platform.ui-base-url`, or `platform.public-base-url` when that is blank, and bootstrap writes the
  latter. So the dev stack needs no setup step. `scripts/stack-origin.sh` adds another origin to
  both lists and sets `platform.public-base-url` to it through core's settings API, signed in as the
  platform admin with the CLI client; the test stacks run it after
  `acceptance/platform/identity-first-access.sh`. A rerun changes nothing.
- Dev values only (passwords, encryption key, internal token, identity's RSA signing key
  `JWK_SET` and `KN_IDENTITY_HASH_KEY`, the edge's P-256 signing key
  `compose/kn/edge-assertion-signing-key.test-only.pem`, mounted as the compose secret
  `kn_edge_assertion_signing_key` for `KN_EDGE_ASSERTION_SIGNING_KEY_FILE`). No stack file sets
  `KN_ASSERTION_PUBLIC_KEYS`: `kn serve` derives it, so core and identity trust the edge alone.
  `compose.yaml` never sets `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`; only the test stack's override
  does. Ports bind to 127.0.0.1 and move with `KN_DEV_HTTP_PORT`, `KN_DEV_POSTGRES_PORT` and
  `KN_DEV_NATS_PORT`. These are compose variables, never read by a kn binary. The
  `acceptance/platform/` suite reads the streams through the published NATS port. Later slices add their
  services here.

## Native dev loop (`scripts/dev-native.sh`)

**The default for day-to-day work on a laptop.** An image build of `kn` recompiles the whole
workspace in release mode inside Docker's VM (16–28 minutes of many cores); the native build is
incremental. Build an image only when the image or a compose stack is what you are testing.

The dev stack with `kn` on the host: only `postgres` and `nats` run in compose (the script stops
the compose `kn` and `kn-shell`, which hold port 8080), and `kn` is an incremental
`cargo build -p kn` (`KN_PROFILE=release` for a release build) that runs `migrate`, `bootstrap`
and `serve` in turn. Their environment is compose.yaml's own, read with `docker compose config`
and rewritten for the host (service names → `localhost`, the edge's key → its test-only file), so
the dev values keep one source. The shell is Vite: `pnpm dev` in `kn-shell/`, at
`http://localhost:5173`, which the seed already admits; `KN_SHELL_URL` points the edge's page
routes at it. It is the stack of `./dev` (above): the same project, ports and data, and migrate and
bootstrap are idempotent, so switching between the two keeps the admin and the password. Sign in
with the dev password.

- **One stack per linked worktree.** `./dev env` decides the compose project and the ports for both
  commands (above), with two more ports here: Vite's (from 5173) and the CLI config's (from 8091).
  `scripts/dev-native.sh env` prints them as exports. A `KN_DEV_*_PORT` or `COMPOSE_PROJECT_NAME`
  the caller sets wins.
- **Stopping.** A linked worktree's Postgres and NATS stop when the script exits, and keep their
  data. Run `scripts/dev-native.sh down` before you remove the worktree: it deletes that stack's
  containers and volumes. It refuses in the main checkout.
- **The shell.** The script prints the command that serves it on the stack's shell port:
  `KN_SHELL_DEV_EDGE=<edge> pnpm --filter kn-shell run dev --port <port>`. The seed admits only
  `http://localhost:5173`, so only when the shell's port is another one, start the script once with
  `ADMIN_PASSWORD=<the admin's password>`: it then runs `scripts/stack-origin.sh` to add that origin.
- **`/cli/config.json`** (what `kelta auth login` reads, spec p5/19): kn-cli's entrypoint
  (`--print`) writes it from the same issuer base, a static server on
  `127.0.0.1:${KN_DEV_CLI_PORT:-8091}` serves it, and `KN_CLI_URL` points the edge's `/cli/**` at
  it, so `kelta auth login --base-url http://localhost:8080/dev` needs no `--issuer`.
- **`platform.public-base-url`**: native module calls (kn-mcp, kn-notify) are signed with
  `{platform.public-base-url}/api/modules`, so while it is blank they answer `503
  MODULE_SIGNING_UNAVAILABLE`. `kn bootstrap` writes it (`KN_BOOTSTRAP_APP_URL`).
- The script waits on its children (the static server and serve) and stops both on exit.

## Test stack (`compose/overlays/test.yaml`)

`docker compose -f compose.yaml -f compose/overlays/test.yaml up --build --wait`
runs the dev stack as the `acceptance/` suites need it: the real edge in `kn serve` (spec
p1/10; the test edge of spec p1/09a §6 is retired).

- Clients use the dev stack's one port, `KN_DEV_HTTP_PORT` (default 8080): shell
  `http://localhost:8080/<slug>/…`, issuer `http://localhost:8080/auth/<slug>`, API
  `http://localhost:8080/<slug>/api/…`. A second stack
  next to the dev stack needs its own project name (`-p`) and its own three `KN_DEV_*_PORT`s.
- The override sets `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` on `kn` and gives the admin first
  access by claim link on `kn-bootstrap` (below). It signs nothing and trusts no other key: core
  and identity trust the edge alone, as on the dev stack.
- **First access by claim link** (spec p1/09b Q9, X10), as on a real install: the override leaves
  out `KN_BOOTSTRAP_LOCAL_PASSWORD` (a name without a value, since Compose ignores a `!reset` of one
  name once two files have merged the `environment`; the gate overlay leaves out
  `KN_BOOTSTRAP_APP_URL` too, for an older pinned `kn`). It runs `kn bootstrap
  --claim-link-out /tmp/kn-claim-link` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` empty: the admin
  gets a link, never a password. `acceptance/platform/identity-first-access.sh` copies
  the link out of the exited `kn-bootstrap` container (`docker compose … cp
  kn-bootstrap:/tmp/kn-claim-link -`), redeems it with `OIDC_PASSWORD` and prints `OIDC_ISSUER`
  and `OIDC_USERNAME`; with `TENANT_SLUG` it bootstraps a second tenant whose admin is not the
  platform admin. Run it once after `up`: an `up` before the link is redeemed fails at
  `kn-bootstrap` (the file exists) until `down`.
- **The suites' refresh client** (spec p1/09b):
  `acceptance/platform/identity-refresh-client.sh` signs the stack admin in and adds a body-refresh copy
  of the SPA client to `identity.clients` through core's settings API, then prints
  `OIDC_REFRESH_CLIENT_ID` and `OIDC_REFRESH_REDIRECT_URI`. No stack file seeds a test client.
- **The shell's origin** (spec p1/11 X4): after first access, `ADMIN_PASSWORD=<the admin's new
  password> scripts/stack-origin.sh` (with the stack's `KN_DEV_HTTP_PORT`) adds the stack origin
  to the SPA client and `identity.cors.allowed-origins`, as on the dev stack (above).
- Only this override and the split ones (`compose/overlays/split.test.yaml`, and again
  `compose/overlays/split.p4.test.yaml`, below) set `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`; `compose.yaml` and `compose.split.yaml`, which installs
  copy, never do (spec p1/09a Q8). `kn/tests/compose.rs` checks it, that the edge signs with the
  dev key file and neither file sets `KN_ASSERTION_PUBLIC_KEYS` or another key, that the issuer
  base is under `/auth` on the one published port, that `kn-shell` is in the default stack behind
  the edge, and that each test stack's bootstrap writes a claim link with the password variable
  empty; it checks the split and gate stacks too (below). `ci.yml` runs it
  (the `kn` test shards) on changes to any compose file or `compose/` (`monorepo/affects.toml`).

## Split stack (`compose.split.yaml`)

```bash
eval "$(python3 scripts/distribution.py env)"
docker compose -f compose.split.yaml up --wait                            # dev
docker compose -f compose.split.yaml -f compose/overlays/split.test.yaml up --wait # for the suites
```

Phase 3 adds `compose/overlays/split.p3.yaml` (`x-kn-phase: 3`) after the Phase 2 overlays: `kn-core`'s
`KN_NOTIFY_INTERNAL_URL=http://kn-notify:8081` for `smtp-login` credential tests (spec p3/05
C17). It is not in `compose/overlays/split.p2.yaml`, since a released Phase 2 kn-core refuses the name.
Phase 4 adds `compose/overlays/split.p4.yaml` (`x-kn-phase: 4`) after it: `kn-core`'s
`KN_IDENTITY_INTERNAL_URL=http://kn-identity:8081`, the edge's JWKS address, for principal-token
grants (spec p4/02 C22), and `KN_NATIVE_MODULE_URLS=kn-notify=http://kn-notify:8081/modules/kn-notify`,
kn-notify's module routes on its internal listener, for core's signed native calls (spec p4/07
C16). A Phase 4 split `kn-core serve` exits `78` without `KN_IDENTITY_INTERNAL_URL`, and a released
Phase 3 kn-core refuses both. Phase 4's kn-core and kn-identity refuse `KN_NOTIFY_INTERNAL_URL`,
which `compose/overlays/split.p2.yaml` (kn-identity) and `compose/overlays/split.p3.yaml` (kn-core) set, and compose
cannot drop one key an earlier file set: so `compose/overlays/split.p4.yaml` restates both services'
`environment` with `!override` (compose.split.yaml's values, then Phase 4's), and
`compose/overlays/split.p4.test.yaml` sets kn-identity's `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` again. It also
makes `kn-core` depend on `kn-notify-migrate` (spec p4/07 D7: core reads the registry's
distribution versions at startup only, so it starts once kn-notify registered its version), and
`kn-bootstrap` too: kn-notify's migrate installs kn-notify into every tenant (spec p4/07 C27), adding
its permissions to the System Administrator profile, which moves the admin's subject generation.
Run after the bootstrap, it revoked the admin's claim link (`claim_link.refused`, `user-changed`;
gate run 43731207970, split).
`kn/tests/compose.rs › phase_four_split_stack_reaches_notify_natively_and_sets_no_notify_internal_url`
checks the restated values against compose.split.yaml's.

One service per binary, the shape a split install runs (spec p1/12 → The split topology). The
homelab staging app (homelab-argo `kelta-next-staging/`, spec `specs/ops/homelab-staging.md`) runs
the same shape in Kubernetes, with fresh sealed secrets and TLS, on the cluster's shared CNPG
Postgres (PostgreSQL 18; the gate runs 15) and Mailpit, with its own NATS (the shared one holds
today's Kelta production streams under the same names) and its own MinIO for kn-files (Garage
ignores `If-None-Match: *`, which kn-files' store self-test refuses);
the images reach it through `staging-mirror.yml`, which copies `distribution.yaml`'s images by
digest into the homelab registry (secrets `KN_STAGING_REGISTRY*`). It builds nothing: every platform image is
`distribution.yaml`'s, by digest, through the `*_IMAGE` variables (`up` refuses an unset one).
Project name `kelta-next-split`; Postgres and NATS are `compose/infra.yaml`'s.

- **Services**: `kn-core-migrate` (kn-core `migrate`) → `kn-identity-migrate` (kn-identity
  `migrate`) → `kn-bootstrap` (`kn bootstrap` from the all-in-one image, a Job in Kubernetes) →
  `kn-core` ×2 (spec p1/12 D3) → `kn-identity` (internal listener 8081: the JWKS for the edge) →
  `kn-edge` (the one published port, `127.0.0.1:${KN_DEV_HTTP_PORT:-8080}`), plus `kn-shell`.
- **Origins** (spec p1/12 D2): the app on `http://app.localhost:8080`, the issuer base on its own
  origin `http://auth.app.localhost:8080` (empty path): two origins of one site, as in
  production. Browsers and curl resolve `*.localhost` to loopback; Node needs `--add-host` (the
  gate runner) or `/etc/hosts`. The shell signs in after `scripts/stack-origin.sh` with
  `STACK_ORIGIN=http://app.localhost:8080` and `ISSUER=http://auth.app.localhost:8080/<slug>`.
- **Keys and tokens**: `compose.yaml`'s dev values. The edge signs with the test-only PEM (a
  Compose secret); core and identity get its public half written out as
  `KN_ASSERTION_PUBLIC_KEYS` (no `kn serve` derives it here). One `KN_INTERNAL_TOKEN` in edge,
  core and identity; identity's `JWK_SET` and `KN_IDENTITY_HASH_KEY` (also in `kn-bootstrap`, for
  `kn identity-client-secret`) and `KELTA_ENCRYPTION_KEY` are the dev stack's. The
  `x-encryption-key` anchor also passes `KELTA_ENCRYPTION_KEY_PREVIOUS` (blank by default) to
  core and identity, the ring's retired keys (specs p2/21, p5/05 C5); `compose/overlays/split.p4.yaml`'s
  restated environments carry it too.
- **`compose/overlays/split.test.yaml`**: `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` on `kn-identity`, and
  first access by claim link on `kn-bootstrap`, as `compose/overlays/test.yaml` does. The
  `acceptance/platform/` scripts take the split service names (`kn-core`, `kn-identity`, `kn-edge`, `kn-core-migrate`,
  `kn-bootstrap`, `nats`).
- `kn/tests/compose.rs` checks the public half matches the PEM, the shared token and dev values,
  the origins, that only the edge is published, and that the stack names only
  `distribution.yaml`'s image variables.

## Phase 3 test stacks (`compose/overlays/p3.test.yaml`, `compose/overlays/split.p3.test.yaml`)

Spec p3/15 C17, C18: the git connector's cases push to a GitHub stand-in, never to github.com.

```bash
# all-in-one
docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/p3.test.yaml up --build --wait
# split: Phase 3 images in the *_IMAGE variables (`eval "$(python3 scripts/distribution.py env)"`)
docker compose -f compose.split.yaml -f compose/overlays/split.test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/split.p2.yaml -f compose/overlays/split.p3.yaml -f compose/overlays/split.p3.test.yaml up --wait
```

- **`github-stand-in/`** (its `README.md` is the manual): `server.mjs`, one Node 24 file with no
  dependency and its state in memory, serves spec p3/15 §7's GitHub paths over HTTPS on 443 for
  the host `github-stand-in`, and the test-only admin API (Annex A) over HTTP on 8080. From spec
  p6/10 C20 the same listener serves the echo API for the hosts `api.stand-in.test` and
  `api-private.stand-in.test` (Phase 6 overlays, below). Its CA, `certs/ca.test-only.pem`, permits only
  `DNS:github-stand-in`, `DNS:api.stand-in.test` and `DNS:api-private.stand-in.test` (`nameConstraints`;
  the leaf names all three), and its key was never written under the repo; `certs/` is a security path (rule 10, `.github/security-paths.yaml`).
  `ci.yml`'s `GitHub stand-in` job runs its `node --test` and `smoke.sh` on each change that
  touches it, and the `Images` job pushes `ghcr.io/kelta-io/kn-github-stand-in:<commit>` from
  `main` (the digest is in the job summary). `github-conformance.yml`, manual and outside the gate, runs
  `conformance.mjs` against two scratch github.com repositories with the repository secret
  `KN_GITHUB_CONFORMANCE_TOKEN` and fails unless the transcript equals `conformance/expected.json`.
- **`compose/github-stand-in.yaml`** (`x-kn-phase: 3`, so released Phase 1 and 2 distributions
  leave it out): the one stand-in definition, pinned by digest, `sysctls` so `node` binds 443,
  healthy once `/_admin/health` answers. Only the admin API is published, on
  `127.0.0.1:${KN_DEV_GITHUB_PORT:-8027}`; port 443 is reached on the stack's network.
- **The overlays** (`x-kn-phase: 3`): `compose/overlays/p3.test.yaml` follows `compose/overlays/test.yaml` and
  `compose/overlays/p2.yaml`; `compose/overlays/split.p3.test.yaml` follows `compose/overlays/split.p3.yaml`. Each includes
  the stand-in and mounts its CA as the compose config `github-stand-in-ca` on core's service
  (`kn`, `kn-core`), with `KN_TLS_EXTRA_CA_FILE` naming the file. Both need Phase 3 images: a
  released Phase 1 or 2 core refuses the variable (`78`). `kn/tests/compose.rs` checks them, and
  that no other compose file sets `KN_TLS_EXTRA_CA_FILE`, names the CA or includes the stand-in: a
  dev stack used with a real token never trusts a test CA.
- **`KN_PHASE=3`**: `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `github-stand-in:443` to the platform setting `net.egress.allowed-hosts` (the stand-in's address
  is private, spec p3/05 C22), keeping its entries and writing nothing when it is listed;
  fixtures.sh also bootstraps the git tenant `gate-git`, which no other case writes.
  `acceptance/gate/env.sh kn-automation` gives `acceptance/automation` tenant A's accounts and
  `GIT_TENANT_BASE_URL`, `GIT_TENANT_TOKEN` (the git admin's session), `GIT_TENANT_PAT` (that
  admin's PAT), `GITHUB_STAND_IN_URL` (`http://localhost:${KN_DEV_GITHUB_PORT:-8027}`, unless the
  caller sets it: `gate.sh` gives a Phase 3 runner `http://github-stand-in:8080`) and
  `GITHUB_STAND_IN_API` (`https://github-stand-in`).
- The gate (spec p3/16 C4): `distribution.py stack-files` layers, for each phase from 3,
  `compose/overlays/p<m>.yaml`, the topology's test overlay (`compose/overlays/p<m>.test.yaml`, or
  `compose/overlays/split.p<m>.yaml` and `compose/overlays/split.p<m>.test.yaml`), then `compose/overlays/p<m>.gate.yaml`,
  each optional and each marked `x-kn-phase: m`. `compose/overlays/p3.gate.yaml` resets the stand-in's ports
  and sources the config `github-stand-in-ca` from `KN_GATE_GITHUB_STAND_IN_CA`, which `gate.sh`
  reads from `github-stand-in/certs/ca.test-only.pem` from phase 3 and forwards to compose and the
  runner, as the role script and edge key are.

## Phase 4 test stacks (`compose/overlays/p4.test.yaml`, `compose/overlays/split.p4.test.yaml`)

Spec p4/01 C24: the module host's cases fetch module versions from the module fixture
(`acceptance/modules/support/module-fixture.mjs`), an HTTPS server the Playwright worker runs for
the one host `module-fixture` on port 8443. The overlays (`x-kn-phase: 4`) follow the Phase 3 test
overlays:

```bash
GH_TOKEN=$(gh auth token) docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/p3.test.yaml -f compose/overlays/p4.test.yaml up --build --wait
docker compose -f compose.split.yaml -f compose/overlays/split.test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/split.p2.yaml -f compose/overlays/split.p3.yaml -f compose/overlays/split.p3.test.yaml \
  -f compose/overlays/split.p4.yaml -f compose/overlays/split.p4.test.yaml up --wait
```

- **Trust**: core's service (`kn`, both `kn-core` replicas) gets `KN_TLS_EXTRA_CA_FILE` naming the
  compose config `test-ca-bundle`, `compose/test-ca-bundle.test-only.pem`: the GitHub stand-in's
  CA, then the fixture's (`acceptance/modules/support/certs/ca.test-only.pem`), then Phase 5's
  (the relay stand-in's, the SNS fixture's and Keycloak's, below), each permitting only its
  stand-in's names (one each, but the GitHub stand-in's three, spec p6/10 C20).
  `kn/tests/compose.rs` checks the bundle is exactly those five files, in that order
  (`compose/overlays/p4.test.yaml` says how to rebuild it).
- **Name**: `extra_hosts: ["module-fixture:host-gateway"]` on core's service, so the fixture on
  this machine answers. In the gate, `compose/overlays/p4.gate.yaml` (all-in-one) and
  `compose/overlays/split.p4.gate.yaml` (split, which `distribution.py stack-files` layers in place of the
  shared gate overlay) reset it and take the bundle by content from `KN_GATE_TEST_CA_BUNDLE`; the
  runner container joins the stack's network as `module-fixture` (spec p4/15 wires both in
  `gate.sh`).
- **Address**: `KN_PHASE=4` makes `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `module-fixture:8443` to `net.egress.allowed-hosts`, an exact host and port, keeping its entries.
- **No isolated origin** (spec p4/16 C19): the stacks set no `edge.isolated-ui.origin` and add
  no `module-ui.localhost` host; module UI code, and the origin that held it, is retired.
- No other compose file names `module-fixture` or the bundle (`kn/tests/compose.rs`), except
  `compose/modules.yaml`, which names the fixture only as the installed modules' proxied base URLs.
- **The module services** (spec p4/12 C25, p4/15 C4, C7; `compose/modules.yaml`, which both
  Phase 4 test overlays include), each in a compose profile, so a local stack starts them only
  when asked:
  - profile `modules`, the modules the stack installs (`--profile modules`):
    - `stripe-mock` (Stripe's API mock, by digest, `distribution.yaml`'s `infrastructure`) listens
      on 12111 on the stack's network and publishes no port; only kn-billing calls it.
    - `kn-billing`, built from its repo's git context (`KN_DEV_BILLING_REF`, default `v0.2.1`;
      healthy once its probe listener answers `/livez` on 8081; `/readyz` stays 503 until its
      first call fetches the platform's keys, spec p4/10 C8, gate run 43631074481) with
      `GH_TOKEN`: the BuildKit secret `GIT_AUTH_TOKEN` reads the context and `github_token` its
      kn-sdk-rust git dependency (`compose/modules.yaml`). It runs with `KN_BILLING_STRIPE_API_BASE=http://stripe-mock:12111` and the
      test-only `KN_BILLING_STRIPE_INSECURE_HTTP=true`, keeps its install store on the volume
      `kn-billing-state`, and publishes its own port on `127.0.0.1:${KN_DEV_BILLING_PORT:-8091}`:
      the cases read that address as `KN_BILLING_URL`.
    - `kn-module-stub`, kn-sdk-rust's conformance stub (spec p4/10 C33, C34), built from
      the kn-sdk-rust mirror's git context (`KN_DEV_SDK_REF`, default `v0.37.3`; `compose/modules.yaml`). Its own port is
      `127.0.0.1:${KN_DEV_STUB_PORT:-8092}` (`CONFORMANCE_STUB_URL`). Its image is distroless, so it
      has no healthcheck: `acceptance/gate/fixtures.sh` waits for its `/livez` (spec p4/15 C8).

    The stack reaches each through the module fixture's proxy (`KN_MODULE_BASE_URL`
    `https://module-fixture:8443/kn-billing`, `/kn-alerting`, `/kn-support`, `/kn-campaigns` and `/conformance-stub`, spec p4/10 C35), so core
    trusts nothing new. Each verifies calls against the issuer
    `{platform.public-base-url}/api/modules` and reads the JWKS and the API at the edge on the
    stack's network: the defaults are the all-in-one stack's (`http://localhost:8080`,
    `http://kn:8080`); a local split stack sets
    `KN_DEV_MODULES_PLATFORM_ORIGIN=http://app.localhost:8080` and
    `KN_DEV_MODULES_EDGE_URL=http://kn-edge:8080` before `up` (compose variables, never read by a
    kn binary).
  - profile `tenant-modules`, the Phase 6 tenant modules (`--profile tenant-modules`; spec p6/01
    C15):
    - `kn-alerting`, built from its repo's git context (`KN_DEV_ALERTING_REF`, default `v0.2.0`)
      with `GH_TOKEN`, as kn-billing is; healthy once `/livez` answers on 8081; install store on
      the volume `kn-alerting-state`; its own port `127.0.0.1:${KN_DEV_ALERTING_PORT:-8093}` (the
      stub has 8092), which the cases read as `KN_ALERTING_URL`. The stack reaches it at the
      fixture's `/kn-alerting`. The Phase 6 gate overlays run it by digest (below).
    - `kn-alerting-previous` (spec p6/11 D5), kn-alerting at the tag before the pinned one
      (`KN_DEV_ALERTING_PREVIOUS_REF`, default `v0.1.0`), for the upgrade case: install store on
      `kn-alerting-state`, shared with `kn-alerting` (one module across the upgrade: the current
      version answers the notices of an install the previous one took), its own port
      `127.0.0.1:${KN_DEV_ALERTING_PREVIOUS_PORT:-8095}` (`KN_ALERTING_PREVIOUS_URL`), reached at
      the fixture's `/kn-alerting-previous`.
    - `kn-support` (spec p6/05 C27), built the same way (`KN_DEV_SUPPORT_REF`, default `v0.3.0`),
      install store on `kn-support-state`, its own port `127.0.0.1:${KN_DEV_SUPPORT_PORT:-8094}`
      (`KN_SUPPORT_URL`), reached at the fixture's `/kn-support`. TEST ONLY configuration:
      `KN_SUPPORT_INSECURE_HTTP=true`; it reads SES mail from MinIO (`KN_SUPPORT_S3_HOSTS`
      `minio:9000`), uploads to kn-files' links on `store.localhost:${KN_DEV_MINIO_PORT:-9000}`
      (`KN_SUPPORT_FILES_HOSTS`; MinIO's alias on the stack's network, so only the default port
      9000 works), and fetches the SNS fixture's certificate at `sns-fixture:8444` (a
      `host-gateway` entry, as for `kn`), trusting its own copy of
      `compose/test-ca-bundle.test-only.pem` (`KN_TLS_EXTRA_CA_FILE`); those three names are its
      `KN_SUPPORT_EGRESS_ALLOWED_HOSTS`. Its inbound cases need the Phase 6 test overlay (MinIO).
      The Phase 6 gate overlays run it by digest (below).
    - `kn-campaigns` (kn-dev spec p6/08 C23), built the same way (`KN_DEV_CAMPAIGNS_REF`, default
      `v0.1.1`), install store on `kn-campaigns-state`, its own port
      `127.0.0.1:${KN_DEV_CAMPAIGNS_PORT:-8096}` (`KN_CAMPAIGNS_URL`), reached at the fixture's
      `/kn-campaigns`. It calls only the platform (kn-notify's port, records, its quota), so it has
      no test host, CA or egress entry. The Phase 6 gate overlays run it by digest (below; spec
      p6/11 C9).
  - profile `conformance`, the conformance probe's modules: `kn-module-stub-conformance` and
    `kn-billing-conformance`, each trusting the kit's issuer `http://kn-conformance:9000/api/modules`
    and naming no service of the stack (kn-billing's Stripe base is `https://stripe.invalid`). The
    kit makes its keys per run, so a module the stack installed cannot be its target. Neither is
    ready until a kit run serves its keys, so no healthcheck reads `/readyz`: kn-billing's checks
    `/livez`, since `up --wait` refuses a disabled healthcheck (gate run 43626310595).
    Spec p6/11 C6 adds `kn-alerting-conformance` and `kn-support-conformance` the same way, from
    the tenant modules' build contexts, and C9 `kn-campaigns-conformance`. kn-support's twin gets no S3, SNS or egress host, no plain
    HTTP and no CA (the kit's records API holds no mailbox, so every inbound call is `404` before
    any fetch); its required `KN_SUPPORT_FILES_HOSTS` is the filler `files.example.com:443`, as in
    kn-support's own `conformance.yml`, which nothing calls.
  - profile `kit`, `kn-conformance` (kn-sdk-rust's conformance kit): only
    `docker compose run --rm --use-aliases kn-conformance run …` starts it, one run per target
    (`acceptance/modules/conformance.sh`); `up` never does.

  `compose/overlays/split.p4.test.yaml` declares the two build secrets, since the split stack builds
  nothing else. Only this file sets `KN_BILLING_STRIPE_INSECURE_HTTP` or names `stripe-mock`, and
  only it and the Phase 4 and Phase 6 gate overlays define a module service
  (`kn/tests/compose.rs › only_the_p4_test_overlays_run_the_module_services`).
- **The module services in the gate** (spec p4/15 C4, C5): `compose/overlays/p4.gate.yaml` and
  `compose/overlays/split.p4.gate.yaml` run them by `KN_BILLING_IMAGE`, `KN_MODULE_STUB_IMAGE` and
  `KN_CONFORMANCE_IMAGE` (`distribution.yaml`; the stub and the kit come from kn-sdk-rust's image
  jobs at the SDK tag every service builds with, which `distribution.py check` enforces), reset
  their builds and the build secrets, publish no port, and clear the profiles of all but the kit,
  so `up` starts them. The installed modules start once the edge is healthy; on split they use the
  split origin's issuer and `kn-edge`. The Phase 6 twins (`kn-alerting-conformance`,
  `kn-support-conformance`, `kn-campaigns-conformance`) only lose their builds there and keep their profile: with the build
  secrets reset, a build that still names them makes `COMPOSE_PROFILES=kit,conformance docker
  compose config` (`conformance.sh` `stack_config`) refuse the project (gate pair 45286621949).
  `kn/tests/compose.rs ›
  the_phase_four_gate_overlays_reset_the_fixture_name_and_pass_the_bundle_by_content` pins both.
- **kn-notify's conformance replica** (spec p4/15 C6; `compose/overlays/split.p4.gate.yaml` only, since
  the all-in-one stack's core keeps its internal API on `kn`'s loopback): `kn-notify-conformance`
  sets `KN_NOTIFY_MODULE_CALL_JWKS_URL` to the kit's native JWKS route
  (`http://kn-conformance:9000/internal/modules/module-call-jwks`), which no other compose file
  sets. It shares no state with the platform: its own database `kn_notify_conformance`
  (`kn-notify-conformance-db` creates it, `kn-notify-conformance-core-migrate` runs core's
  migrations on it, `kn-notify-conformance-migrate` kn-notify's), its own NATS
  `nats-conformance`, and `mailpit:127.0.0.1` in its hosts. It reads settings and tenants from the
  platform's `kn-core`. `acceptance/modules/conformance.sh` copies tenant A's row into its
  database and recreates it before the kit's run (`kn/tests/compose.rs ›
  the_notify_conformance_replica_shares_no_state_with_the_platform`).

## Phase 5 overlays (`compose/overlays/p5.yaml`, `compose/overlays/split.p5.yaml`, `compose/overlays/p5.test.yaml`, `compose/overlays/split.p5.test.yaml`)

Spec p5/19 C25: the CLI's files. `compose/overlays/p5.yaml` (both topologies) runs `kn-cli` from
`KN_CLI_IMAGE` (a Phase 5 distribution's pin, or a local `docker build` of kn-cli tagged and
exported as `KN_CLI_IMAGE`): nothing built, nothing published, read-only with a `/tmp` tmpfs,
`KELTA_AUTH_ISSUER_URI` the all-in-one issuer base. `compose/overlays/split.p5.yaml` gives it the split
stack's issuer base and sets `KN_CLI_URL=http://kn-cli:8080` on `kn-edge`; `compose/overlays/p5.test.yaml`
sets it on `kn` (all-in-one test and gate stacks). The edge serves `/cli/**` (`cli.files`) from
it. A kn-edge before p5/19 refuses `KN_CLI_URL`, so only Phase 5 overlays set it
(`kn/tests/compose.rs › the_kn_cli_service_is_in_the_phase_5_overlays_only_unpublished_with_kn_cli_url_on_the_edge`).

```bash
docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/p2.yaml -f compose/overlays/p3.test.yaml \
  -f compose/overlays/p4.test.yaml -f compose/overlays/p5.yaml -f compose/overlays/p5.test.yaml up --build --wait
```

Spec p5/12 → The relay stand-in: `compose/overlays/p5.test.yaml` includes `compose/mailpit-relay.yaml`, a
second Mailpit (the platform sink's image, by digest) that plays a tenant's own relay:
`mailpit-relay:587` with STARTTLS and AUTH required, the one test-only login in
`compose/mailpit-relay/auth.test-only.txt`, its leaf certificate under a CA that permits only
`DNS:mailpit-relay` (`compose/mailpit-relay/gen-certs.sh`; the CA is the third in
`compose/test-ca-bundle.test-only.pem`, which `kn` trusts through `compose/overlays/p4.test.yaml`), and its
API on `127.0.0.1:${KN_DEV_MAILPIT_RELAY_PORT:-8026}`. `scripts/stack-origin.sh` and
`acceptance/gate/fixtures.sh` with `KN_PHASE=5` add `mailpit-relay:587` to
`net.egress.allowed-hosts`; `fixtures.sh` also bootstraps the relay tenant `gate-relay`, and
`acceptance/gate/env.sh kn-platform-modules` hands the suite the relay variables. The split
stack's Phase 5 test overlay runs it too (spec p5/23 C5) and gives `kn-notify` the bundle
(`KN_TLS_EXTRA_CA_FILE`, the config `test-ca-bundle`). Only those two overlays run it
(`kn/tests/compose.rs › only_phase_five_test_stacks_run_the_relay_stand_in`,
`› split_kn_notify_mounts_the_test_ca_bundle`).

Spec p5/06 → The test IdP: both Phase 5 test overlays include `compose/keycloak.yaml`, Keycloak
26 (`quay.io/keycloak/keycloak`, by digest) in `start-dev` with everything in memory. It serves
HTTPS only, on `keycloak:8443`, with a test-only leaf under a CA that permits only `DNS:keycloak`
(`compose/keycloak/gen-certs.sh`, a security path; the CA's key is never written under the repo).
The CA is the fifth in `compose/test-ca-bundle.test-only.pem`. `KC_HOSTNAME=https://keycloak:8443`
fixes one origin on the front and back channel, so every issuer is
`https://keycloak:8443/realms/<realm>`. It is healthy once `/health/ready` answers on the management
port 9000 (plain HTTP, not published). Only HTTPS is published, on
`127.0.0.1:${KN_DEV_KEYCLOAK_PORT:-8443}`: the suite's `KEYCLOAK_URL`. The master realm's admin is
`admin` / `keycloak-test-only` (local-only literals: `KEYCLOAK_ADMIN`, `KEYCLOAK_ADMIN_PASSWORD`
for `acceptance/auth`).

- **Trust**: `kn` (core's discovery job and kn-identity's token and JWKS calls in one process) and
  the split stack's `kn-core` replicas already trust the bundle through the Phase 4 test overlays.
  `compose/overlays/split.p5.test.yaml` gives it to `kn-identity` as `KN_TLS_EXTRA_CA_FILE`, through the
  config `test-ca-bundle` that `compose/overlays/split.p4.test.yaml` defines and it does not redefine, so
  the Phase 4 split gate overlay's by-content source stays.
- **Address**: `KN_PHASE=5` makes `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `keycloak:8443` to `net.egress.allowed-hosts`, keeping its entries.
- **Port**: the module fixture (`acceptance/modules`, also used by `acceptance/auth`'s p5/01 cases)
  listens on `0.0.0.0:8443` of this machine. A stack that publishes Keycloak on 8443 and a run that
  starts the fixture collide: set `KN_DEV_KEYCLOAK_PORT` (and `KEYCLOAK_URL`) to another port then.
- `kn/tests/compose.rs › phase_five_test_overlays_trust_the_bundle_and_include_keycloak` and
  `› no_install_includes_keycloak` check it. `distribution.py` discovers it as Phase 5
  infrastructure (`keycloak`), so a Phase 5 `pin` lists its image and `check` requires it.

```bash
eval "$(python3 scripts/distribution.py env)"
docker compose -f compose.split.yaml -f compose/overlays/split.test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/split.p2.yaml -f compose/overlays/split.p3.yaml -f compose/overlays/split.p3.test.yaml \
  -f compose/overlays/split.p4.yaml -f compose/overlays/split.p4.test.yaml -f compose/overlays/p5.yaml \
  -f compose/overlays/split.p5.yaml -f compose/overlays/split.p5.test.yaml up --wait
```

Spec p5/17 C32, C33 → the telemetry backends: `compose/lgtm.yaml` defines `lgtm`
(`grafana/otel-lgtm` by digest, distribution.yaml `infrastructure.lgtm`): OTLP/HTTP on 4318, Tempo
on 3200, Loki on 3100, on the stack's network only, no published port. `compose/overlays/p5.test.yaml`
(all-in-one) and `compose/overlays/split.p5.test.yaml` (split, layered after `compose/overlays/split.p5.yaml`)
include it and set `OTEL_EXPORTER_OTLP_ENDPOINT=http://lgtm:4318` on the platform's own services
only (`kn`; or `kn-core`, `kn-edge`, `kn-identity`, `kn-notify`, `kn-mcp`, `kn-observability`).

Spec p5/23 C5 → the Phase 5 native modules on split: `compose/overlays/split.p5.yaml` runs `kn-observability`
(`KN_OBSERVABILITY_IMAGE`) and `kn-mcp` (`KN_MCP_IMAGE`) by image. Each has a migrate one-shot that
registers its module version after kn-notify's (`kn-notify-migrate`, then
`kn-observability-migrate`, then `kn-mcp-migrate`, the order of `kn migrate`), and both `kn-core`
replicas and `kn-bootstrap` start after them (core reads the distribution versions at startup
only, spec p4/07 D7). Each serves its module calls on 8080 under `/modules/<id>` and its health on
the probe listener 8081 (`/actuator/health/readiness`, compose's healthcheck). Both call core at `KN_CORE_INTERNAL_URL=http://kn-core:8080` with the stack's module
issuer `http://app.localhost:8080/api/modules`; kn-mcp also calls the platform API at
`KN_MODULE_API_BASE=http://kn-edge:8080` with the caller's delegated token, kn-identity's routes too:
for those it sends the `Host` of `KELTA_AUTH_ISSUER_URI`, which its split binary requires (spec p8/06 R18). Both `kn-core` replicas
get the whole `KN_NATIVE_MODULE_URLS`: Phase 4's kn-notify and kn-identity, then
`kn-observability=http://kn-observability:8080/modules/kn-observability` and
`kn-mcp=http://kn-mcp:8080/modules/kn-mcp`, then `kn-files=http://kn-files:8080/modules/kn-files`,
the modules and base paths `kn` serves on its loopback
(`kn/tests/compose.rs › both_topologies_serve_the_same_native_modules`).
- **kn-files on split from Phase 5**: `kn-files-migrate` (`migrate`, after `kn-mcp-migrate`, the
  order of `kn migrate`) and `kn-files` (`serve`) from `KN_FILES_IMAGE`, with the same bootstrap
  values; module calls on 8080 under `/modules/kn-files`, health on 8081. `kn serve` composes
  kn-files at every phase, and kn-mcp's consent names its `KN_FILES__USE` and routes (spec p8/05
  C9, C10): without it kn-mcp's install plan has the blocker `PERMISSION_UNKNOWN`, so the split
  stack runs it from Phase 5 as all-in-one does. Its store and `files.store.*` settings join at
  Phase 6 (below); until then its routes answer `503`. The gate's fixtures
install kn-mcp in tenant A on both topologies (`fixtures.sh` step 9). `scripts/stack-origin.sh` with `KN_PHASE=5` (which
`fixtures.sh` runs) sets `observability.traces.query-url` = `http://lgtm:3200` and
`observability.logs.query-url` = `http://lgtm:3100` and (spec p5/18 C19)
`observability.metrics.query-url` = `http://lgtm:9090`, writing nothing when they already hold them.
No other file runs `lgtm` or sets the endpoint
(`kn/tests/compose.rs › lgtm_and_the_otlp_endpoint_only_in_phase_5_test_overlays`).

Spec p5/23 C8 → the OpenID conformance suite: `compose/oidf.yaml` (`x-kn-phase: 5`, profile
`oidf`) runs the suite's server, nginx and mongo at `kn-identity/conformance/pins.env`'s digests
(`distribution.yaml` `infrastructure.oidf-*`) with `network_mode: container:${KN_GATE_RUNNER_CONTAINER}`:
they share the gate runner's network namespace and `/etc/hosts`, so they reach the stack's issuer
through `loopback.mjs`. Only the Phase 5 gate overlays include it, and only
`acceptance/identity/oidf.sh` starts it (`up` cannot: the runner does not exist yet)
(`kn/tests/compose.rs › only_the_phase_five_gate_overlays_run_the_openid_conformance_suite`).
The suite needs an https issuer (spec p5/23 D2), and kn-identity's issuer is its bootstrap value, so
the plans run against a twin: `oidf.sh` starts `compose run -d --no-deps` of the stack's own `kn`
(all-in-one) or `kn-identity` and `kn-edge` (split), named `<runner>-oidf-op` (the edge) and
`<runner>-oidf-identity`, with the issuer base `https://op.conformance.test` plus the stack's issuer
path and the edge's public scheme `https`, and removes them on exit. `oidf-front`, the suite's pinned
nginx with this file's `nginx.conf`, terminates TLS for `op.conformance.test` on the runner's
`127.0.0.3:443` (gate.sh's host entry) with the test-only leaf of `compose/oidf/gen-certs.sh`, by
content from `KN_GATE_OIDF_CERT` and `KN_GATE_OIDF_KEY`, and proxies to the edge twin. The CA
(`KN_GATE_OIDF_CA`) is in no CA bundle: only `oidf.sh` checks the front with it.

Spec p5/23 C6 → the Phase 5 gate overlays: `compose/overlays/p5.gate.yaml` (all-in-one) and
`compose/overlays/split.p5.gate.yaml` (split, layered in place of the shared one by `distribution.py
stack-files`), each last, close the published ports of `keycloak` and `mailpit-relay` (`lgtm`
publishes none) and take every committed test-only file those stand-ins and `lgtm` mount by content:
`keycloak-cert`, `keycloak-key`, `lgtm-tempo`, `mailpit-relay-cert`, `mailpit-relay-key` and
`mailpit-relay-auth` from `KN_GATE_KEYCLOAK_CERT`, `KN_GATE_KEYCLOAK_KEY`, `KN_GATE_LGTM_TEMPO`,
`KN_GATE_RELAY_CERT`, `KN_GATE_RELAY_KEY` and `KN_GATE_RELAY_AUTH`, which `scripts/gate.sh` reads
from the files (a CI runner's daemon cannot see the checkout). The all-in-one overlay also resets
`kn`'s `sns-fixture` host entry: in the gate the runner container is `sns-fixture` on the stack's
network. The split overlay also runs the conformance twins `kn-mcp-conformance` and
`kn-observability-conformance` (spec p5/23 C9; profile `conformance`, started by
`acceptance/modules/conformance-p5.sh`): the pinned images as native modules that trust the kit's
issuer and native JWKS route, behind the stack's test-only internal token in the content config
`conformance-internal-token`, and read core's internal API, which is why they are split only
(`kn/tests/compose.rs › the_phase_five_conformance_twins_trust_the_kit`). They build nothing and
change nothing else
(`kn/tests/compose.rs › the_phase_five_gate_overlays_close_the_stand_ins_ports_and_pass_their_files_by_content`).

Spec p5/18 C2, C19 → span metrics: `compose/lgtm.yaml` mounts `compose/lgtm/tempo.yaml` (a security
path) over the image's Tempo config at `/otel-lgtm/tempo-config.yaml`. It keeps the image's
settings and adds the `span-metrics` processor only: an include filter on `span.kn.entry = true`,
the dimensions `kn.tenant.id`, `kn.entry`, `kn.route`, `http.request.method`,
`http.response.status_code`, every intrinsic dimension off, no dimension mappings, 8 buckets. It
remote-writes to the image's Prometheus (`http://lgtm:9090`), whose `/-/ready` the healthcheck
waits for. The image's Prometheus also takes the services' own OTLP metrics, so the test stack
meets C23's separate org only in that those carry no `kn_tenant_id`; `kn/tests/compose.rs`
checks the mounted config.

```bash
docker compose -f compose.split.yaml -f compose/overlays/split.test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/split.p2.yaml -f compose/overlays/split.p3.yaml -f compose/overlays/split.p3.test.yaml \
  -f compose/overlays/split.p4.yaml -f compose/overlays/split.p4.test.yaml -f compose/overlays/p5.yaml \
  -f compose/overlays/split.p5.yaml -f compose/overlays/split.p5.test.yaml up --wait
```

## Phase 6 overlays (`compose/overlays/p6.test.yaml`, `compose/overlays/split.p6.test.yaml`)

Spec p6/04 C1, C17 → kn-files and its store. Each file declares `x-kn-phase: 6`, so
`distribution.py` reads them only for a Phase 6 distribution, and `stack-files --phase 6` layers
them after Phase 5's (there is no shared `compose/overlays/p6.yaml` or `compose/overlays/split.p6.yaml`: the
split stack runs kn-files from `compose/overlays/split.p5.yaml`, above). The gate overlays are below (Phase 6 gate overlays). The
kn-ui-runtime suite's signature cases (`controls-input.spec.ts`, spec p2/45) need this stack: they
are `forSlice('p6/04')`, so they run at the Phase 6 gate, not Phase 5's.

- **The store** (`compose/minio.yaml`, included by both test overlays; TEST ONLY): `minio`
  (Chainguard's MinIO build, by digest; the upstream `minio/minio` and `minio/mc` images are no
  longer published) on `http://minio:9000`, published on `127.0.0.1:${KN_DEV_MINIO_PORT:-9000}`,
  data in the volume `minio-data`; and the one-shot `minio-init` (Chainguard's MinIO client, by
  digest), which makes the bucket `kn-files`, the policy `kn-files-store` (C3's: `s3:PutObject`,
  `GetObject`, `DeleteObject` on `t/*`, `s3:ListBucket` with `s3:prefix` `t/*`) and the key
  `kn-files-test` with it; and, for kn-support (spec p6/05 C27), the bucket `ses-inbound` and the
  read-only key `KNSUPPORTSESTEST0001` (`s3:GetObject` on `ses-inbound/*` only; upper case to
  match an AWS access key id's shape). MinIO also answers as `store.localhost` on the stack's
  network, the host kn-files signs links for. The root login and the keys are local-only test
  literals. MinIO has no
  per-bucket CORS (it refuses `PutBucketCors`), so the server's own
  (`MINIO_API_CORS_ALLOW_ORIGIN`) admits the two shell origins, `http://localhost:<port>` and
  `http://app.localhost:<port>`. `kn` (all-in-one) and `kn-files` (split) start after
  `minio-init`.
- **Document generation rates** (spec p6/12 §7): with `KN_PHASE=6`, `acceptance/gate/fixtures.sh`
  (`put_setting`) and `scripts/stack-origin.sh` (`write_setting`) write the platform values
  `documents.generate.max-per-user-per-hour` 10000, `…-per-tenant-per-hour` 100000 and
  `…-flow-per-tenant-per-hour` 100000, so a suite rerun within the hour never meets the defaults;
  automation's rate case lowers tenant A's value for its own duration. No compose file writes a
  setting.
- **Fixtures**: `acceptance/gate/fixtures.sh` with `KN_PHASE=6` (step 11) waits for the store,
  stores the key as the platform credential `kn-files-store` (type `kn-files-s3-access-key`),
  writes `files.store.bucket`, `.region`, `.path-style`, `.credential`, `.public-endpoint`
  (`http://store.localhost:9000`, a site of its own, apart from `localhost` and `app.localhost`, as C3's
  site check requires) and `.endpoint` (`http://minio:9000`) last,
  and sets tenant A's `kn-files-sweep` every minute. It adds the store's origin to
  `edge.connect-origins` only when the public endpoint is https (that setting takes https origins
  only), so the test stacks' shell CSP does not admit a browser upload; the black-box cases
  upload from Node. Overrides: `KN_GATE_FILES_STORE_ENDPOINT`, `_PUBLIC_ENDPOINT`, `_ACCESS_KEY`,
  `_SECRET_KEY`, `KN_GATE_FILES_READY`.
- **The echo API** (spec p6/10 C20): both test overlays give the GitHub stand-in (which the
  Phase 3 test overlay runs) the network aliases `api.stand-in.test` and `api-private.stand-in.test`, the
  only change a non-Phase-3 file makes to it (`kn/tests/compose.rs`). `/echo/**` there answers
  and records each request (`github-stand-in/README.md` → The echo API), read on the stand-in's
  admin API (`GET /_admin/echo/requests?tag=…`). `scripts/stack-origin.sh` and
  `acceptance/gate/fixtures.sh` with `KN_PHASE=6` add `api.stand-in.test:443` to the platform setting
  `apis.call.private-hosts` (the private `host:port`s an API call may reach once a tenant approves
  the host), keeping its entries; neither name goes in `net.egress.allowed-hosts`, which never
  opens an API call, and `api-private.stand-in.test` goes in no list, so its private address stays
  blocked. `acceptance/gate/env.sh kn-automation` at phase 6 also exports `API_STAND_IN_URL` (the
  stand-in's admin API, `GITHUB_STAND_IN_URL`'s value), `API_STAND_IN_HOST=api.stand-in.test` and
  `API_STAND_IN_PRIVATE_HOST=api-private.stand-in.test`. The names answer only once
  `compose/github-stand-in.yaml` pins an image built with the echo API and the three-name leaf.
- **Pins**: `distribution.yaml` gets `infrastructure.minio` and `infrastructure.minio-init` from
  the first Phase 6 pin (`distribution.py pin --phase 6` reads them from `compose/minio.yaml`); at
  phase 5, `check` reads no Phase 6 file, and a pin of either would fail it ("no compose file
  runs it"). `KN_FILES_IMAGE` comes from the same pin.

```bash
# all-in-one
docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/p2.yaml -f compose/overlays/p3.test.yaml \
  -f compose/overlays/p4.test.yaml -f compose/overlays/p5.yaml -f compose/overlays/p5.test.yaml -f compose/overlays/p6.test.yaml \
  up --build --wait
# split
eval "$(python3 scripts/distribution.py env)"
docker compose -f compose.split.yaml -f compose/overlays/split.test.yaml -f compose/overlays/p2.yaml \
  -f compose/overlays/split.p2.yaml -f compose/overlays/split.p3.yaml -f compose/overlays/split.p3.test.yaml \
  -f compose/overlays/split.p4.yaml -f compose/overlays/split.p4.test.yaml -f compose/overlays/p5.yaml \
  -f compose/overlays/split.p5.yaml -f compose/overlays/split.p5.test.yaml \
  -f compose/overlays/split.p6.test.yaml up --wait
```

### Phase 6 gate overlays (`compose/overlays/p6.gate.yaml`, `compose/overlays/split.p6.gate.yaml`)

Spec p6/11 C5, C6. Both declare `x-kn-phase: 6`; `distribution.py stack-files --phase 6` layers
the all-in-one one after `compose/overlays/p6.test.yaml` and, on split, `compose/overlays/split.p6.gate.yaml` in its
place after `compose/overlays/split.p6.test.yaml`, so the split file carries everything the shared one does.

- **The tenant modules by digest**: `kn-alerting`, `kn-alerting-previous`, `kn-support` and
  `kn-campaigns` (spec C9) from `KN_ALERTING_IMAGE`, `KN_ALERTING_PREVIOUS_IMAGE`,
  `KN_SUPPORT_IMAGE` and `KN_CAMPAIGNS_IMAGE` (`distribution.py env`,
  named from each `modules` key, spec C7), with `build: !reset null`, `profiles: !reset []` and
  `ports: !reset []`, each started by `up` once the edge is healthy (`kn`; `kn-edge` on split, with
  the split origin's issuer and `kn-edge`'s JWKS and API, as kn-billing's). The gate ignores
  `KN_DEV_*_REF`, the local build refs.
- **kn-support** loses its `sns-fixture:host-gateway` entry (the runner container is
  `sns-fixture` on the stack's network from phase 5), and its `support-test-ca-bundle` comes by
  content from `KN_GATE_TEST_CA_BUNDLE`, which `gate.sh` sets from phase 4.
- **MinIO** and `minio-init` publish no port. kn-files runs from `compose/overlays/split.p5.yaml`'s
  pinned image already.
- **The twins**: `kn-alerting-conformance`, `kn-support-conformance` and `kn-campaigns-conformance` from the modules' image
  variables, build reset, profile cleared so `up` starts them. `kn-files-conformance`, split only
  (`compose/overlays/split.p6.gate.yaml`, profile `conformance`), from `KN_FILES_IMAGE`, as
  `compose/overlays/split.p5.gate.yaml`'s kn-mcp twin: a native module trusting the kit's issuer and native
  JWKS route behind the stack's internal token (the config `conformance-internal-token` of
  `compose/overlays/split.p5.gate.yaml`, layered before it), reading core's internal API, which the
  all-in-one stack keeps on `kn`'s loopback. `acceptance/modules/conformance-files.sh` starts it.
- The build secrets are reset; nothing else changes. `kn/tests/compose.rs ›
  the_phase_six_gate_overlays_publish_no_port_build_nothing_and_read_configs_by_content`,
  `› the_tenant_modules_run_by_digest_on_both_topologies`,
  `› kn_support_has_no_host_entry_in_the_gate` and
  `› the_phase_6_conformance_twins_name_no_stack_service` pin them.

## Phase 8 test overlay (`compose/overlays/p8.test.yaml`)

Spec p8/07 §6 → the client document host. `compose/overlays/p8.test.yaml` (`x-kn-phase: 8`, layered
last after a Phase 5 or 6 test stack; `split.p8.test.yaml` is its split counterpart, which
`distribution.py stack-files` layers) includes `compose/client-docs.yaml`, the only file that
defines `client-docs`: the OpenID conformance suite's pinned nginx
(`infrastructure.oidf-nginx`'s image; `scripts/distribution.py` `SHARED_IMAGES` checks it) with
`compose/client-docs/nginx.conf`, serving HTTPS on 443 as `client-docs.test` (a network alias) on the
stack's network, no published port. It publishes the URL clients' metadata documents of
`acceptance/auth/fixtures/client-docs/` (one config each) and two generated families,
`/family/<id>` and `/loopback/<id>` (acceptance/auth's README lists them). Its test-only leaf is under
a CA that permits `DNS:client-docs.test` alone (`compose/client-docs/gen-certs.sh`, a security
path; the CA's key is never written); the CA is the sixth in `compose/test-ca-bundle.test-only.pem`,
which `kn` and the split stack's `kn-identity` already trust, so the overlay changes no platform
service. Its address is private: `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` (from
`KN_PHASE=5`, only when kn-identity defines the setting) add `client-docs.test:443` to
`identity.client-metadata-documents.private-hosts`, never to `net.egress.allowed-hosts` (spec p8/07
C8). A gate's Docker daemon cannot see the checkout, so `compose/overlays/p8.gate.yaml` (layered on
every gate stack from phase 8, both topologies) takes the host's nginx.conf, leaf, key and documents
by content from the `KN_GATE_CLIENT_DOCS_*` variables `scripts/gate.sh` reads, for the gated p8/07
cases (`acceptance/gate/p8.yaml`, group `mcp-oauth`). A new document needs its config in
`compose/client-docs.yaml`, its line there and its variable in `gate.sh`
(`kn/tests/compose.rs › only_the_phase_eight_test_overlays_run_the_client_document_host`,
`› the_phase_nine_gate_stack_reads_no_checkout_file`).

```bash
# all-in-one (split: the Phase 5 split test stack's files, then compose/overlays/split.p8.test.yaml)
docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/p2.yaml -f compose/overlays/p3.test.yaml \
  -f compose/overlays/p4.test.yaml -f compose/overlays/p5.yaml -f compose/overlays/p5.test.yaml -f compose/overlays/p8.test.yaml \
  up --build --wait
```

## Custom domains stand-ins (`compose/pebble.yaml`) and overlays

Kn-dev spec p9/10 §6, p9/14 C5. `compose/pebble.yaml` (`x-kn-phase: 9`) is the one definition of
the two stand-ins the custom domains cases need, both pinned by digest, on the stack's default
network and on the network `domains` (`10.254.53.0/24`):

- **`dns-stand-in`**: `pebble-challtestsrv` as the DNS core asks for proofs. DNS on 8053 (UDP and
  TCP) at the fixed address `10.254.53.53`, because `domains.dns.resolvers` takes `ip:port`. Every
  `A` query answers `10.254.53.10`, the edge's TLS address, and no `AAAA`. Its management API
  (`/set-txt`, `/clear-txt`) is `http://dns-stand-in:8055` on the stack's network (the gate's
  `DNS_STAND_IN_URL`) and published locally as `127.0.0.1:${KN_DEV_DNS_STAND_IN_PORT:-8055}`.
- **`pebble`**: the test ACME CA, `https://pebble:14000/dir`, with its config inline (`tlsPort`
  8443) and `-dnsserver` the stand-in, so its `tls-alpn-01` validation of any host reaches the
  edge's TLS listener. It validates at once (`PEBBLE_VA_NOSLEEP`), never rejects a good nonce at
  random and reuses no authorization. Its management API is `https://pebble:15000` (published
  locally as `127.0.0.1:${KN_DEV_PEBBLE_MANAGEMENT_PORT:-15000}`): `/roots/0` is the root of the
  certificates it issues, made anew at each start, which the suite reads as `CUSTOM_HOST_CA_FILE`.
- The config `pebble-minica`: Pebble's published test root
  (`compose/pebble/pebble-minica-root.test-only.pem`, the image's `test/certs/pebble.minica.pem`,
  whose key is public; a security path), which core trusts for the directory's HTTPS
  (`KN_DOMAINS_ACME_CA_FILE`). Pebble's own server certificate names `localhost` and `pebble` and
  expires 2027-10-03; a newer image brings a new one.

Three overlays include it:

- **`compose/overlays/kms.yaml`** (all-in-one, layered last on a local test stack; spec p10/18): the
  KMS stand-in (`compose/kms-stand-in`, Node, no dependency) runs as a sidecar in `kn`'s network
  namespace and `kn` gets `KN_KEY_PROVIDER=kms`, `KN_KMS_ENDPOINT=http://127.0.0.1:8200` (the one
  plain-HTTP destination the bootstrap allows) and `KN_KMS_TOKEN`. Test only.
- **`compose/overlays/connectors.yaml`** (all-in-one, layered last on a local test stack; spec p10/16
  R36): the vendor stand-in (`compose/vendor-stand-in`, Node, no dependency; build context the repo root
  with its own `Dockerfile.dockerignore`) serves HTTPS on 443 as `vendor.stand-in.test` (alias on the
  stack's network; the node user binds 443 through `sysctls`) and an admin API on 8080 published as
  `127.0.0.1:${KN_DEV_VENDOR_STAND_IN_PORT:-8031}` (the suites' `VENDOR_STAND_IN_ADMIN`). Its CA is
  name-constrained to that host, generated by `gen-certs.sh`, and is the seventh in
  `compose/test-ca-bundle.test-only.pem`; the CA and the overlay are security paths. `KN_CONNECTORS=1`
  in `scripts/stack-origin.sh` adds `vendor.stand-in.test:443` to `net.egress.allowed-hosts` and
  `apis.call.private-hosts`. Suite env: `VENDOR_STAND_IN_ADMIN`, `VENDOR_STAND_IN_HOST`,
  `VENDOR_CALLBACK_BASE`, `VENDOR_CLIENT_ID`, `VENDOR_CLIENT_SECRET`. Test only.
- **`compose/overlays/domains.yaml`** (all-in-one, layered last on a local test stack): `kn` gains
  `KN_EDGE_TLS_PORT=8443` (published as `127.0.0.1:${KN_DEV_EDGE_TLS_PORT:-8443}`, the suite's
  `EDGE_TLS_URL`), the CA, and the fixed address `10.254.53.10` on `domains`.
- **`compose/overlays/p9.test.yaml`** and **`split.p9.test.yaml`**, the Phase 9 test overlays the gate
  stacks layer: core (`kn`, or both `kn-core` replicas) joins `domains` with the CA, and the edge
  (`kn`, or `kn-edge`) listens for TLS on 8443. The gate runs two replicas, which cannot share one
  fixed address, so `edge-tls-front` holds `10.254.53.10`: the pinned conformance nginx
  (`SHARED_IMAGES`) passing TCP through to `kn:8443` or `kn-edge:8443` (`stream`, no TLS
  termination; the edge's SNI checks still see the client's handshake).
- **`compose/overlays/p9.gate.yaml`** and **`split.p9.gate.yaml`** publish no port and take the CA
  by content from `KN_GATE_PEBBLE_CA` (`scripts/gate.sh` reads it from the file from phase 9).
  `split.p9.gate.yaml` also moves `domains` to `10.254.54.0/24` (the same host addresses, and
  `acceptance/gate/fixtures.sh` points core at `10.254.54.53` on split): both topology jobs can
  share one Docker daemon, which refuses a second network on a subnet in use.

Locally, `scripts/stack-origin.sh` with `KN_DOMAINS=1` writes the fixtures: the platform values
`domains.dns.resolvers` (`["10.254.53.53:8053"]`), `domains.acme.directory-url`,
`domains.acme.terms-of-service-agreed` (`true`) and `domains.takeover.confirm-seconds` (`5`, so the
takeover case confirms within its checks), `pebble:14000` in `net.egress.allowed-hosts`, and
`TENANT_SLUG`'s own `quota.max-custom-domains` and `quota.custom-domain-adds-per-day` as `null`
(`scripts/test_stack_origin.py › test_the_domains_overlay_writes_its_fixtures`). In the gate,
`acceptance/gate/fixtures.sh` step 13 writes the same (spec p9/14 C4). `distribution.py pin
--phase 9` takes the two images into `infrastructure` (`dns-stand-in`, `pebble`).
`kn/tests/compose.rs` checks it all (`the_phase_nine_gate_overlays_*`,
`pebble_and_the_dns_stand_in_join_both_topologies`, `the_phase_nine_gate_stack_reads_no_checkout_file`,
`kn_core_trusts_pebbles_directory_ca_by_content`).

```bash
docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/domains.yaml up --build --wait
# after first access (compose/overlays/test.yaml):
KN_DOMAINS=1 ADMIN_PASSWORD=… scripts/stack-origin.sh
curl -sf --cacert compose/pebble/pebble-minica-root.test-only.pem https://localhost:15000/roots/0 >/tmp/pebble-root.pem
```

## The push service stand-in (Phase 6)

`compose/push-stand-in.yaml` is a browser and its push service in one small Node server
(`compose/push-stand-in/server.mjs`, the pinned `node` image, its files mounted as configs; spec p6/14
R16). `p6.test.yaml` and `split.p6.test.yaml` include it, and the gate overlays carry its files by
content. It answers `https://push.stand-in.test` on the stack network with a test-only certificate.

- `KN_WEB_PUSH_STANDIN=https://push.stand-in.test,/etc/kn/web-push-stand-in.pem` on `kn`, or on
  `kn-core` and `kn-notify`, makes it the whole provider list: such a stack cannot reach a real push
  service. A process with this value and a public `KELTA_AUTH_ISSUER_URI` exits `78`. Its root is in no
  shared CA bundle.
- The admin API is `http://127.0.0.1:${KN_DEV_PUSH_STAND_IN_PORT:-8034}/_admin` (`http://push-stand-in:8080`
  in the gate): `POST /subscriptions` makes one, `GET /subscriptions/{id}` lists what it received,
  decrypted and with its signature checked, `PUT /subscriptions/{id}` scripts its answers
  (`status` `201`, `404`, `410`, `429` or `503`, `times`, `retryAfter`, `delayMs`). Give the suite its
  base as `PUSH_STAND_IN_URL`.
- `compose/push-stand-in/gen-certs.sh` makes its certificates again. Its tests:
  `node --test compose/push-stand-in/test/*.mjs`.

## Phase 10 LLM provider and analytics standby overlays

Two opt-in test additions exercise the Phase 10 outbound and extraction contracts.

- `compose/overlays/llm.yaml` runs `llm.stand-in.test:443` on the stack network. Layer it
  after `compose/overlays/p4.test.yaml` so core trusts the eight-certificate test CA bundle;
  the eighth CA names only the LLM stand-in. After claiming first access, run
  `KN_LLM_STAND_IN=1 scripts/stack-origin.sh`. Point `LLM_STAND_IN_ADMIN` at
  `http://127.0.0.1:${KN_DEV_LLM_STAND_IN_PORT:-8032}` for the automation suite's
  `llm-step.spec.ts`. Supply the platform admin session variables as well as the tenant session.
- `compose/overlays/analytics-replica.yaml` needs a fresh Compose project. The primary
  initializes two fixture logins and a standby starts from a physical base backup, with no
  host-published port. Set `ANALYTICS_REPLICA_COMPOSE_PROJECT` to the isolated project's name
  and run the automation suite's `analytics-replica.spec.ts` and `analytics-events.spec.ts`
  from a machine with access to that Docker project. The test pauses and resumes only the
  fixture standby. The core monitor uses its read-only fixture login.

## Gate stacks (`compose/overlays/gate.yaml`, `compose/overlays/split.gate.yaml`)

The gate (spec p1/12) runs each topology as dev stack + test override + gate override:
`compose.yaml compose/overlays/test.yaml compose/overlays/gate.yaml` (all-in-one) and `compose.split.yaml
compose/overlays/split.test.yaml compose/overlays/split.gate.yaml` (split), with `up --no-build --wait`.

- `compose/overlays/gate.yaml` replaces every build of `compose.yaml` with `distribution.yaml`'s image
  (`KN_IMAGE` for `kn`, `kn-migrate` and `kn-bootstrap`; `KN_SHELL_IMAGE`), drops the build
  secrets and runs `kn` ×2 (each replica its own edge, core and identity).
- Both publish **no host port** (`ports: !reset []`): gate stacks and developers' stacks on one
  Docker daemon never collide. The runner container joins the stack's network and forwards its
  own `127.0.0.1:8080` to the edge (`acceptance/gate/loopback.mjs`).
- Both hand the role init script and the edge's key over **by content**
  (`configs`/`secrets` from the variables `KN_GATE_POSTGRES_INIT` and `KN_GATE_EDGE_SIGNING_KEY`):
  on a homelab runner the Docker daemon is the node's and cannot see the runner's checkout, so a bind
  mount or a `file:` source from it would be empty. The dev and split stacks use files.
- `kn/tests/compose.rs` checks no port, no bind mount, the content-sourced config and secret,
  the pinned image variables and the replicas.
