# The all-in-one `kn` binary

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## All-in-one binary (`kn/`)

`kn/` is the cargo package of the all-in-one `kn` binary (spec p1/01): every service in one
process for dev, CI and small installs. It wires the same `service()` values as the split
binaries; `kn::services()` is the only list, and a test asserts it equals the union of
`kn::SPLIT_BINARIES`. A new service crate joins both lists in the same PR. `kn` is a member of the root Cargo
workspace and depends on the service crates by path (spec ops/monorepo D4). The Pingora fork
`kelta-io/pingora` is public: the root `Cargo.toml` carries its `[patch.crates-io]` table
(`[patch]` applies only in a workspace root), and `kn/tests/pingora_fork.rs` fails unless the root
`Cargo.lock` takes every Pingora crate from the fork (spec p1/10 → Pingora), under the one
required check.

**The `kn` image** (spec p1/12, D4; spec ops/monorepo D8, D10): `ci.yml`'s `Images` job builds
`kn/Dockerfile` with the repo root as context on every push to `main` that affects `kn`, and
pushes `ghcr.io/kelta-io/kn:<commit sha>` (the digest is in the job summary); a main push that does
not affect it re-tags the previous commit's image. Pull requests build no image.
`kn/Dockerfile.dockerignore` admits only the workspace's Rust inputs, and the build needs no SSH
key and no token: `docker build -f kn/Dockerfile -t kn .`.

**The `kn` binary for macOS and Linux**: after a green main `ci`, `main-binaries.yml` replaces
the GitHub prerelease `kn/main` (`kn-darwin-arm64.tar.gz`, `kn-linux-x64.tar.gz`; [`ci.md`](ci.md) →
Main binaries).

**`kn serve`** (`kn/src/serve.rs`, a security path: it builds the edge's trust; spec p1/01 Q10,
spec p1/10) runs the edge in front of core and identity:

- The edge (`kn_edge::service`) holds the public listener on `SERVER_PORT`, the custom hosts' TLS
  listener on `KN_EDGE_TLS_PORT` when set (`Listeners::tls`, kn-dev spec p9/10 R22), and the
  health-only listener on `KN_EDGE_HEALTH_PORT` when set (an intake serving kn-service's health router alone:
  every axum listener of a process serves every service's routes).
- Core, identity and notify serve one loopback listener on an ephemeral port
  (`kn::serve::LOOPBACK`), which only the edge calls. `main()` hands its bound address to the edge
  as the `kn-core`, `kn-identity` and `kn-notify` upstreams (routes, `/internal/**`,
  `GET /internal/jwks`) and to identity and notify as core's address (unless `KN_CORE_URL` is
  set). `KN_IDENTITY_URL`, `KN_IDENTITY_INTERNAL_URL` and `KN_NOTIFY_URL` are refused (`78`): they
  would be ignored. Identity runs in `Topology::AllInOne`, so its `GET /internal/jwks` joins core's
  `/internal/**` there.
- Native modules (spec p4/07 C15, C16): `Outbound.native_modules` is kn-notify's native address on
  the loopback listener, `kn-notify=http://127.0.0.1:<port>/modules/kn-notify`, where kn-notify's
  module routes (`GET /health`, `POST /actions/email`, `POST /jobs/email-log.retention`,
  `POST /ports/kn-notify.send/send`, `POST /credential-tests/smtp-login`) join the listener. Core
  calls each as a signed native call (`aud` `kn-native://kn-notify`, no `Kn-Access-Token`), and
  kn-notify verifies it with core's module-call ring from `GET /internal/modules/module-call-jwks`;
  kn-notify serves no `/internal/**` route and accepts `KN_INTERNAL_TOKEN` on none (C24).
  kn-identity is the second native module (kn-dev spec p5/08 C24):
  `kn-identity=http://127.0.0.1:<port>/modules/kn-identity`, where its
  `POST /jobs/authorization.retention` joins the listener, verified the same way
  (`kn/tests/identity.rs › core_runs_identity_retention_as_a_native_job`). An
  explicit `KN_NATIVE_MODULE_URLS` is refused (`78`), and `KN_NOTIFY_INTERNAL_URL` is declared by no
  service any more, so it is refused as an unknown `KN_*` name
  (`kn::serve::tests::native_module_urls_are_the_loopback_and_explicit_is_refused`).
  kn-observability (spec p5/17 C28, C32) is the second native module: `kn_observability::service`
  in `Topology::AllInOne`, its `config::VARS` in `DECLARED_VARS`, `SERVICE_NAMES` in
  `SPLIT_BINARIES`, its routes (`GET /health`, `GET /routes/requests`, `/routes/requests/{trace}`,
  `/routes/logs`) under `/modules/kn-observability` on the loopback listener, which is its entry
  `kn-observability=http://127.0.0.1:<port>/modules/kn-observability`; core's internal API is its
  `KN_CORE_INTERNAL_URL` unless that is set (`kn::tests::observability_is_a_split_binary_and_a_service`,
  `kn/tests/modules.rs › observability_routes_answer_through_the_loopback_listener`). kn-mcp
  (kn-dev spec p5/14 C21) joins the same way: `kn_mcp::service`, its `config::VARS`, its
  `SERVICE_NAMES`, its route `mcp` (`GET`/`POST /routes` and `/routes/`) and `GET /health` under
  `/modules/kn-mcp`, the entry `kn-mcp=http://127.0.0.1:<port>/modules/kn-mcp`; its
  `KN_MODULE_API_BASE` is the edge's own public listener on loopback
  (`http://127.0.0.1:<SERVER_PORT's bound port>`) unless that is set, where it reads kn-identity as
  `KELTA_AUTH_ISSUER_URI` says the edge serves it (spec p8/06 R18), and it opens no database
  (`kn::tests::kn_mcp_is_composed`, `kn::serve::tests::kn_mcp_reaches_core_and_the_edge_on_loopback`,
  `kn/tests/modules.rs › mcp_initialize_through_the_edge`). kn-files (kn-dev spec p6/04 C1)
  joins the same way: `kn_files::service`, its `config::VARS`, its `SERVICE_NAMES`, its four
  routes, its port `kn-files.attachments`, its job `sweep` and `GET /health` under
  `/modules/kn-files`, the entry `kn-files=http://127.0.0.1:<port>/modules/kn-files`; core's
  internal API is its `KN_CORE_INTERNAL_URL` unless that is set (`kn::tests::serve_composes_kn_files`).
  kn-identity
  sends its mail through core's port broker, `POST /internal/port-calls` with a `Kn-System-Call`
  it signs with its own key (C9, C25), at core's address on the same listener
  (`kn/tests/notify.rs › identity_mail_goes_through_core_to_notify`; the same case checks that the
  packaged invite carries the tenant's brand, spec p5/02 C17: the active theme's logo on an allowed
  `edge.image-origins` origin and its `primary` on the button). kn-identity reads its sign-in data
  from core on every render (spec p5/02 C7), so two replicas on one database both show a changed
  method label at once (`kn/tests/identity.rs › a_label_change_shows_on_both_replicas`). Every native call's issuer
  is `{platform.public-base-url}/api/modules`: while that platform setting is blank, native calls
  fail with `MODULE_SIGNING_UNAVAILABLE` (identity's mail retries), so each `notify.rs` case sets it.
  A serve started before `kn migrate` needs a restart after it (D7:
  `kn/tests/process.rs › serve_names_kn_migrate_until_migrated`).
- The realtime socket (spec p2/02): the edge upgrades `/{slug}/ws/realtime` (route
  `realtime.socket`, kind `ws`) after the bearer check and tunnels it to core on the loopback
  listener, which selects `kn.realtime.v1`. Core's `realtime revocation view` reads
  `KN_REVOCATIONS` like the edge's, so readiness waits for the bucket there too
  (`kn/tests/edge.rs › a_socket_through_the_edge_reaches_core_as_the_user`).
- Trust: the edge's signing key (`KN_EDGE_ASSERTION_SIGNING_KEY_FILE` or
  `KN_EDGE_ASSERTION_SIGNING_KEY`) is the key core's and identity's `Kn-Assertion` verifiers
  trust. Unset, `KN_ASSERTION_PUBLIC_KEYS` becomes its public half; set, it must list it (`78`).
- `kn::read_config()` reads three configs from the same variables into one `kn::ServeConfig`:
  kn-edge's `EdgeConfig` (all-in-one: no upstream addresses), `kn_config::Bootstrap` with the
  declared names `kn::DECLARED_VARS` (kn-config `ServiceVars`: `kn_core::config::VARS`,
  `kn_identity::config::VARS`, `kn_notify::config::VARS` and `kn_edge_core::bootstrap::VARS`; a
  name two services declare is one name; any other unknown `KN_*` name is still refused), and
  kn-identity's `IdentityConfig` (`KELTA_AUTH_ISSUER_URI`, `JWK_SET`, `KN_IDENTITY_HASH_KEY`,
  …); any problem exits `78`. `KN_EDGE_THREADS` sets the process's worker threads.
- The credentials vault (spec p3/05): `kn_core::service` takes `kn_core::config::Outbound
  { egress_roots, native_modules, principal_tokens }`. `egress_roots` is read once in `config_from` from
  `KN_TLS_EXTRA_CA_FILE` (optional PEM of CA certificates trusted besides the webpki roots, test
  stacks only; kn-egress's `EXTRA_CA_VAR`, which kn-notify's relay TLS reads too; a bad file
  exits `78`, reported once). `KN_WEB_PUSH_STANDIN` (test stacks only, spec p6/14 R16) is read once
  the same way and serves core's enrollment and kn-notify's push delivery alike. Core's `smtp-login` credential test is a native call of kn-notify's
  `POST /modules/kn-notify/credential-tests/smtp-login` there (spec p4/07 C23). Core's capability route `POST /internal/vault/capabilities/notify.smtp/reads`
  (C14), which kn-notify calls per delivery attempt, is on the same loopback listener behind
  `KN_INTERNAL_TOKEN`; the edge never forwards `/internal/**`
  (`kn/tests/notify.rs › notify_reads_its_smtp_credential_through_the_loopback_listener`: a
  STARTTLS relay with the test-only CA in `kn/tests/fixtures/`). `kn protection clear` takes
  `--credential <id>` with `--tenant` or `--platform` (`kn::tests::protection_commands_are_declared`).
- Module principal tokens (spec p4/02 C22): `Outbound.principal_tokens` is the loopback listener
  and the issuer base, so core's token client sends its `principal-grant` assertions to
  identity's `POST /internal/oauth2/token` there, beside `GET /internal/jwks`; an explicit
  `KN_IDENTITY_INTERNAL_URL` is refused (`78`), as the edge's list already does
  (`kn/tests/modules.rs › core_mints_a_principal_token_through_the_loopback_listener`: the test
  builds the client from `ServeConfig::core_outbound`, the values `services` hands core). A
  suspended principal's token is refused at the edge once kn-identity's marker lands (C24,
  `› a_suspended_principals_token_is_refused_at_the_edge`), and a resume revives none: a second
  replica that never saw the marker refuses it by the `statusChangedAt` rule
  (`› resume_revives_no_token`).
- `migrate`, `outbox` and `streams` accept the same declared names (kn-core's `run_with`,
  `outbox_with`, `streams_with`), so they run in the `kn` container. Core reserves the first
  segment of the issuer base's path as a tenant slug (`CoreSegments`, spec p1/10 Q7), in `serve`
  and in `migrate`.
- The edge has no schema and no migrate step: core's steps write its routes, route policies and
  settings (kn-core vendors the kn-edge package) and provision `KN_REVOCATIONS`.
- Readiness waits for every startup task: core's, identity's and the edge's eight (settings,
  NATS subscriptions, tenants, route table, JWKS, revocation view, route policies, PROXY
  settings). Core's include `module registry seed` (spec p4/01 C23): not done until every version
  of the distribution's module seed is in the platform registry with equal digests, and it names
  `kn migrate` until then (`kn/tests/process.rs › serve_waits_for_the_module_seed`). kn-notify's
  startup task of the same name (kn-core's `module_seed::version_check`, spec p4/07 C27) waits the
  same way for kn-notify's own version, which `seed-notify-module` registers. Every process that
  builds the registry reads the registry's distribution versions once at startup
  (`kn_core::module_seed::load_distribution`, spec p4/07 C28, D7): a kn-notify package change
  needs a restart. `kn::serve`'s tests check the edge's internal calls are served on the loopback
  listener and its tasks are registered; `kn/tests/listeners.rs` checks all three listeners
  report the process's readiness and that the health listener serves nothing else.

`kn migrate` is the all-in-one schema and stream writer (spec p1/02, p1/05): it applies
`kn::migrations()` (core first, then each module in dependency order) and runs
`kn::steps(nats)` in the same order (core's `provision-streams`, then
`load-core-metadata-package`, `seed-module-registry` (spec p4/01 C22: the distribution's module
seed, kn-core `metadata/modules/`, as `origin: distribution` platform registry versions, then their
packages' platform content; it replaced `load-system-module-packages`), `edge-routes`,
`edge-route-policies`, `rich-text-ast` (kn-dev spec ops/ui-portability R31: a `text` column of a
field whose type names a codec becomes its `jsonb` documents, one `TenantTx` per tenant, before
reconcile would report it `FAILED`), `reconcile-collection-tables`,
`warn-tenants-on-edge-segments`, `warn-ui-routes-on-reserved-segments` (spec p4/06 C9: a
`ui-routes` row under a reserved first segment) and `warn-response-headers-without-module-profile`
(C11: a stored `edge.response-headers` without the `module` profile) and
`warn-shell-profile-without-connect-origins` (spec p6/04 C16), which only warn (spec p4/16 removed
p4/14's two isolated-UI warnings), `remove-module-ui-settings` (spec p4/16 C4: the stored
`modules.ui.*` values), `remove-theme-appearance` (spec ops/ui-ledger C3: each tenant's stored
`ui.theme.appearance`, one `TenantTx` each), `retire-isolated-ui-settings` (C13: the stored `edge.isolated-ui.origin`,
the `isolated-ui` header profile, `{isolatedUiOrigin}` → `'none'`), and `enqueue-search-reindex`, then identity's
`provision-identity-buckets`, then kn-notify's `provision-notify-stream` and `seed-notify-module`
(spec p4/07 C27: kn-notify registers its own module version, `origin: distribution`, with its
platform content and its tenant content, through kn-core's `module_seed::register`; kn-core no
longer carries kn-notify's package), then kn-observability's `seed-module` (spec p5/17 C9: no
schema, its version only), then kn-mcp's `seed-mcp-module` (spec p5/14 C21, the same), then
kn-files' `provision-files-consumer` (its durable `kn-files-record-deletes` on `KELTA_RECORDS`,
filters `kelta.record.changed.>` and `kelta.record.erased.>`, updated in place on an existing durable)
and `seed-files-module` (spec p6/04 C1; its schema `files` migrates after kn-notify's;
`kn::tests::steps_end_with_the_modules_registering_their_own_versions`), reading only the
`DATABASE_*` and `NATS_*` values through `kn_core::migrate::run`. A service with a schema joins
both lists, and its `service()` gets `kn::MIGRATE_COMMAND`, so a schema that is behind logs "run
`kn migrate`". `provision-streams` also creates the revocation bucket `KN_REVOCATIONS` (spec p1/10,
p1/09b), the search consumer's durable `kn-core-search-indexer` on `KELTA_RECORDS` (spec
p2/32) and the record flows' durable `kn-core-flow-records` there, at the stream's end (spec
p3/07); `enqueue-search-reindex` enqueues one all-collections search job per tenant that has user
collections and never finished one. `serve` runs the consumer as the critical task `search
indexer`, the record flows' consumer as the critical task `flow record triggers` (each record
event starts the active record flows it matches, spec p3/07), and retries, reindex jobs and
coverage walks as the task `search reindex`; its startup
task `search database settings` warns, without gating readiness, when PostgreSQL's
`log_parameter_max_length` is not `0` (`compose/infra.yaml` sets it) or `ts_match_vq` /
`ts_match_qv` is LEAKPROOF. It also creates the stream `KELTA_EVENTS` (`kelta.event.<tenantId>.<eventType>`,
24 h) and the flow events consumer's durable `kn-core-flow-events` at "new" (spec p3/09 C4;
`KELTA_TRIGGERS` is never provisioned): the audit writer copies each stored event of a
triggerable `event-types` entry there through core's outbox, and `serve` runs the consumer as the
critical task `flow event triggers`, which starts the tenant's active event flows. From the kn-core release with spec p4/05, `provision-streams` also creates `KN_MODULE_DELIVERIES` (a work-queue stream on `kn.module.delivery.<tenantId>.<installId>.<key>`) and the module fan-out's durables `kn-core-module-records` on `KELTA_RECORDS` and `kn-core-module-events` on `KELTA_EVENTS`; `serve` runs them as the critical tasks `module record events` and `module catalog events`, and the per-install delivery consumers `kn-module-<installId>` as `module deliveries` (startup tasks `module delivery stream check` and `module delivery consumers`); `kn events dead` lists, replays and discards module deliveries' dead letters too. Identity's step creates its four buckets `KN_IDENTITY_PENDING`, `KN_IDENTITY_CODES`,
`KN_IDENTITY_SESSIONS` and `KN_IDENTITY_TICKETS` and, idempotently, `KN_REVOCATIONS` too.

kn-identity has its own transactional outbox in schema `identity` (its migration
`0002_identity_outbox.sql`, spec p1/09b C18): a revocation enqueues the access tokens' markers in
the revoking `TenantTx`, and kn-identity's own relay (the background task `identity outbox
relay` of its `service()`, on `kn-outbox`) publishes them to `$KV.KN_REVOCATIONS.j.<jti>`, beside
core's relay. Serve is not ready without `KN_REVOCATIONS` (the startup task `revocations bucket
check`); a bucket failure stalls only identity's relay. `kn/tests/process.rs` checks both in the
all-in-one binary (`missing_revocations_bucket_is_not_ready`, `identity_markers_are_relayed`; the
latter also sees the edge refuse the revoked token).

**Jobs** (spec p3/01, runbook kn-core `docs/runbooks/jobs.md`): kn-core's `service()` runs the
background tasks `job scheduler` (every `jobs.scheduler.tick-seconds`, one `TenantTx` per tenant,
due `scheduled-jobs` rows to `job-runs` and queue jobs) and `job workers` (kn-sdk-rust `kn-jobs` on
`public.job_queue`: `jobs.workers`, `jobs.lease-seconds`, `jobs.queue.poll-ms`,
`jobs.max-concurrent-per-tenant`), so `kn serve` and every split `kn-core` replica run both; a slot
runs once across replicas (`FOR UPDATE SKIP LOCKED`). `kn migrate` creates the queue tables with
core's migrations.

`kn events dead list|replay <id>|discard <id>` is kn-core's dead-letter command for the work consumers
(spec p2/11; `kn` embeds it like the commands below, runbook kn-core `docs/runbooks/outbox.md`).

`kn outbox dead list|replay <id>|discard <id>` (`DATABASE_*` only) and `kn streams sync`
(`NATS_*`, and `DATABASE_*` for the stream settings) are kn-core's operator commands (spec p1/05,
runbook kn-core `docs/runbooks/outbox.md`): `kn::cli::Command` embeds kn-core's clap types
(`kn_core::cli::OutboxCommand`, `StreamsCommand`) and runs kn-core's runners
(`kn_core::cli::outbox`, `kn_core::cli::streams(BUILD.name, …)`), so they take the same
arguments, read the same config, exit the same way (`0`, `1`, `78`) and connect to NATS as `kn`.
A service's command joins `kn` the same way: its crate makes the types and runner public, and
`kn` embeds them; never copy one. `kn outbox dead` covers core's queue (`public.outbox_dead`), the audit queues (`audit_queue`,
`identity_audit_queue`) and kn-identity's own (`identity.outbox_dead`): `kn` runs
`kn_core::cli::outbox_with` with `kn_identity::store::outbox_schema()` and `audit_queue_schema()`, and
`list` prints each row's `schema` (spec p1/09b X3, p2/11).

`kn rate-admission check|install|clear <key> [--tenant <id> | --tier <code>]` is kn-core's operator
command for the rate admission authority (spec p2/18, runbook kn-core
`docs/runbooks/rate-admission.md`): `DATABASE_*` only, exit `0`, `1` or `2`. `check` is read-only.

`kn erasure reapply [--tenant <slug>]` (spec p10/08 R40, `kn_core::erasure_cli`) re-applies every erasure
tombstone to the rows of a restored database before it serves traffic: `DATABASE_*` only, exit `0`, `1`
(a tombstone names a collection or field that no longer exists, nothing written for that tenant, or an
unknown tenant) or `78`; idempotent; prints counts only. Run by kn-core `docs/runbooks/erasure.md`.

`kn modules keys rotate [--purpose module-call|principal-grant] [--emergency] [--reason <text>]` is
kn-core's rotation of the module signing rings (spec p4/02 C3, runbook kn-core
`docs/runbooks/module-signing.md`), embedded as `kn_core::module_signing::cli::modules_with`
(`kn::tests::modules_keys_rotate_is_declared`): `DATABASE_*` and the field-key ring, exit `0`, `1`
(too soon, without `--emergency`), `2` usage or `78`. `kn migrate` writes no key: core's startup
task `module signing keys` fills each ring under its lock, and readiness waits for it.

`kn bootstrap [--claim-link-out <path> [--reset-admin-credential]]` and `kn identity-client-secret
<client-id> --out <path>` are kn-identity's one-shot commands (spec p1/09a → Bootstrap, Clients).
`kn/src/identity_commands.rs` (a security path, `.github/CODEOWNERS`) only parses the arguments
with `kn-identity-admin`'s clap types and calls its runners, which own the config, the database
work and the exit codes (`0`, `1`, `2`, `78`). Bootstrap provisions the first tenant, grants its
admin the platform-admin role when no one holds an effective grant, and gives the admin a first
credential: `KELTA_BOOTSTRAP_ADMIN_PASSWORD` (stored with `force_change`) or a claim link written
only to the new `0600` file `--claim-link-out`. Two optional variables (spec ops/dev-quickstart):
`KN_BOOTSTRAP_APP_URL` is the platform's own address, written as `platform.public-base-url` when that
is blank or when both are loopback addresses, so the shell signs in there with no other setting (C3,
C4); `KN_BOOTSTRAP_LOCAL_PASSWORD=true`, for a local stack only, stores the password loopback-only
and with no forced change, and exits `78` unless the issuer is a loopback address (C1, C2). Neither command prints a password, a link or a
secret. A split install runs `kn bootstrap` from the `kn` image as a Job. Both read the
environment with kn-identity's declared names only (kn-identity v0.4.3), so they refuse the
edge's `KN_EDGE_*` and `KN_SHELL_URL` (`78`): run them without the edge's values (the dev stack's
`kn-bootstrap` service), not in `kn serve`'s container.

`kn identity-mfa-rewrap` and `kn identity-mfa-reset --tenant <slug> --user <id>` are kn-identity's
TOTP runners (spec p5/05 C5, C11 → Break-glass), parsed in `kn/src/identity_commands.rs` like the
two above (`identity_mfa_runners_parse`). The rewrap reads `DATABASE_*`, `KELTA_ENCRYPTION_KEY` and
`KELTA_ENCRYPTION_KEY_PREVIOUS` only, rewraps every seed a previous key sealed (one `TenantTx` per
tenant, each factor under its user lock) and prints `rewrapped= current= unreadable=`; it exits
`1` when a seed is unreadable. Run it before retiring a previous key (kn-core
`docs/runbooks/field-keys.md`). The reset is the break-glass for a tenant whose only admin lost
the factor: it needs kn-identity's serve environment, `KN_CORE_URL` included, does the same
transaction as `DELETE I/mfa-factors/{id}`, writes `mfa.reset` with actor `operator` and prints the
sessions it ended (exit `1`: the user has no factor). Neither prints a seed or a code. `kn serve`
passes `KELTA_ENCRYPTION_KEY_PREVIOUS` to kn-identity as it does to core
(`serve::tests::identity_reads_the_previous_key`).

`kn`'s tests run on `postgres: true` databases (`kn_db::testing::TestDatabase`) and a NATS server
in Docker (`kn_nats::testing::NatsServer`), like kn-core's. Test builds compile kn-identity's
password hashing (`argon2`, `bcrypt`, …) at `opt-level = 3`, as kn-identity's workspace does.
The tests that run `kn serve` (`kn/tests/common`) reach every service through the edge, as a
browser or API client does: first access by claim link, the code flow, then the access token
(`kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user`, spec p1/10 C7, M1).
None signs a `Kn-Assertion`: the edge strips a client's.
The tests that run `kn migrate` or `kn serve` (the binaries `config_export`, `edge`, `identity`,
`listeners`, `live_tenants`, `modules`, `notify`, `process`) share the nextest group
`kn-platform-fixtures` (`.config/nextest.toml`, four at a time): each is a whole platform with
~30–45 PostgreSQL connections, so a shard that starts a dozen at once exhausts the test
cluster's `max_connections` and starves the runner, and kn-identity's bounded KV and core calls
then answer the sign-in `503` page. A new binary that starts `kn serve` joins the group's filter.

Three rules of `kn/tests/common` keep those tests deterministic on a loaded shard:

- **Ports.** `free_port()` draws `SERVER_PORT` at random from below the OS's ephemeral range
  (20000 up to Linux's `ip_local_port_range` start, at most 30000, under Kubernetes' NodePort
  range), never with `bind(0)`. Every `kn serve` binds its loopback listener on an ephemeral port, so
  a port picked with `bind(0)` and released could go to another test's loopback listener before
  this test's child binds it. The child then fails to bind, and the test's readiness poll and
  requests reach the other process's loopback listener, which has no edge: core's
  `404 No handler for POST /auth/acme/claim`.
- **Readiness of this child.** `Serve::wait_ready` (and `Serve::ready`) fails at once with the
  log when the child exited, instead of accepting another process's `200`. A `Serve` dropped
  while its test panics prints its last 40 log lines.
- **Settings a call reads at once.** A platform value the test needs before its first call
  (`platform.public-base-url`, the module issuer of native job calls) is written with
  `common::seed_platform_setting` before `kn serve` starts. Written through the API after start,
  it reaches core at once but kn-identity and kn-notify only with the broadcast, so a job run
  queued right after can get `503` on its first attempt and retry only after the type's 60 s
  backoff.

`kn config export --base-url <origin>/<slug> --output <new-directory>` (spec p2/20,
`kn/src/config_export.rs`) writes the tenant's configuration tree through the public API alone: no
`DATABASE_*`, `NATS_*` or service value. The token is `KN_API_TOKEN` or a `0600` `--token-file`,
never an argument. `core_config_tree::verify` checks the whole answer before a byte is written. A
private sibling stage and one `renameat_with(NOREPLACE)` publish it: an existing name is refused,
never replaced, and every step is relative to a held directory handle. Windows refuses: no safe
handle-relative exclusive move exists yet (annex → Windows). Exit `0`, `2` usage, `1` the rest.

`kn config plan`, `apply` and `approve` (spec p2/31 R46, R47, `kn/src/config_export/plan.rs`) are
API clients too: no database or NATS value, a finite deadline and a response cap. `plan` sends the
directory's base files and the selected overlay, refuses a symlink or a path outside the directory,
and with `--out` writes a private plan file; `apply` repeats its digest and consent, and its optional
`--environment` must match the plan. `approve` signs a person in with the browser code flow
(`--issuer`, `--client-id`, default `kelta-cli`) and approves one digest, so a PAT can apply it
once; it keeps no session, so when done it revokes the grant's refresh token at the issuer's
`revocation_endpoint` (spec p5/19 C12; a failed revocation is a warning). Output is counts, actions and keys; `--show-values` adds the changes. Exit `0`, `2` usage,
`1` the rest, and `plan --detailed-exitcode` exits `3` on a non-empty plan.

`kn config test decision-tables [name] [--dir <tree>]` (spec p10/05 R35, `kn/src/config_export/config_test.rs`):
runs the embedded tests of the tree's `decision-tables` items locally with `core-decisions`, the
evaluator the server links; no database, NATS, token or network. It prints `table: test: expected
<json> / actual <json>` for each failing test and a compile fault at its pointer, then a count line.
Exit `0` when every test passes (an empty tree too), `1` for a failing test, a table that does not
compile, an unknown `name` or an unreadable tree.

`kn config bundle pack` and `--bundle` (spec p2/36, `kn/src/config_export/bundle.rs`): `pack`
writes a sealed export and its `seed/` folder as a deterministic `*.kn-bundle.tgz` (ustar as
kn-protocol's `scripts/bundle.mjs`, a pax `path` record for a path ustar cannot hold, gzip with mtime `0`), and refuses an existing name. `plan` and
`apply --bundle <file>` read it with the bundle limits (32 MiB unpacked, 40000 files, regular files
only, `bundle.json`, `tree/` and `seed/` only) and send its tree, manifest and seed records: the
server never receives an archive. A bundle plan is always a merge; `--no-seed` leaves the records
out, and an apply whose seeds fail exits `1`. `kn config pull --checkout <git work tree>
--environment <env>` (spec p2/37 R1–R3, `kn/src/config_export/pull.rs`) makes the checkout's item,
sidecar and selected-overlay files equal the export, keeps every other file and overlay, refuses a
dirty path or a symlink, writes relative to a held directory handle and never commits.

`.github/workflows/config.yml` (spec p2/37 R5–R11, runbook `docs/config-repo.md`) is the reusable
workflow a tenant's configuration repository calls per environment: `plan` (`workflow_run`, fork
stop, PR comment, commit status `config plan / <env>`), `apply` (plan job, then the protected
Environment's job sends that digest) and `drift` (schedule). It takes `kn` out of `kn-image` by
digest, and callers pass `secrets: inherit` so each Environment's `KN_API_TOKEN` reaches only its
job. `.github/scripts/selftest-config.sh` checks it under `ci-template-selftest.yml`.
`config-staging.yml` applies `samples/staging-tree/` to staging's sample tenant on each pin and
then checks drift (spec `specs/ops/homelab-staging.md` §6 V11).

## `kn audit` (kn-dev spec p10/19 R37, R42)

- `kn audit verify <export-dir | files...>`: the offline verifier (`kn_audit::verify`); no database and
  no network. Exit `0` verified, `1` failed (the first failure, class and block named), `78`
  unreadable bundle.
- `kn audit redact --tenant <slug> --user <id> [--login <login>]`: removes the user's personal members
  from the tenant's stored audit rows through `audit_redact`; leaves every leaf and block valid. Needs
  the `DATABASE_*` values only. (Its audit entry `audit-row.redacted` is not written yet.)

## Key provider overlay (kn-dev spec p10/18)

`compose/overlays/kms.yaml` sets `KN_KEY_PROVIDER=kms`, `KN_KMS_ENDPOINT` (plain `http` only to
loopback) and `KN_KMS_TOKEN` (test value) on `kn` and runs the stand-in (`compose/kms-stand-in`) in
`kn`'s network namespace, publishing its control port 8200 to the host for the acceptance suite
(`kn::tests::kms_overlay_declares_the_bootstrap_values`). `kn protection` has `rewrap-keys`.
