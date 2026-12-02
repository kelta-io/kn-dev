# P1.01 — Workspace skeleton: bootstrap config, explicit wiring, health + graceful shutdown, all-in-one and split binaries, CI template, route-table snapshot test

> **Status:** ✅ Built (kelta-io/kn-sdk-rust#1 `v0.1.0`, kelta-io/kn-core#1 and #2 `v0.1.0`, kelta-io/kn-dev#6, kelta-io/kn-dev#7) — Craig reviewed the spec on 2026-10-31 and accepted every recommendation in §5 as written. The acceptance drafts became kn-acceptance's `platform/` suite (kelta-io/kn-acceptance#5, merged); `platform-ops.health-shutdown` is green on both topologies in the Phase 1 parity report (`reports/p1-parity.md`, spec p1/12; `gate.yml` workflow run 41391314036).
> **Repos:** kn-core, kn-dev, kn-sdk-rust · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** Claude Code session in kn-dev, 2026-10-31
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Paths that
start with `homelab-argo/` are the deployment manifests in the `homelab-argo` repo (read on
2026-10-31; cited by path only).

## 1. Scope

Inventory rows: `platform-ops.health-shutdown`.

This slice builds the frame every later slice plugs into. It delivers:

- **`kn-config`** (in kn-sdk-rust): one typed bootstrap config, read from environment variables
  once in `main()`, validated before anything starts.
- **`kn-service`** (in kn-sdk-rust): the `Service` value each crate exports
  (`{name, router, startup tasks, background tasks, health checks}`), the runner that serves
  it, the health endpoints, and graceful shutdown.
- **`kn-core` binary** (split topology): `kn-core serve` runs the core service alone.
  `kn-core migrate` is a stub here; slice 02 fills it.
- **`kn` binary** (all-in-one topology, in kn-dev): one process that runs every service it is
  built with. In this slice that is the core service only; identity (09a) and edge (10) join
  later through the same `Service` value.
- **CI template** (in kn-dev): one reusable GitHub workflow every kn repo calls, with one
  required "Quality Gate" check. kn-core is its first user.
- **Route-table snapshot test**: the core router's method + path table is an `insta` snapshot.

The slice moves no gate suite on its own. It makes the health and shutdown drafts in
`acceptance-drafts/p1-01/` pass on the new stack, and every Phase 1 gate run depends on its
readiness signal (`docker compose up --wait` and the Kubernetes probes wait on it).

Out of scope, owned elsewhere: the DB pool, schema check and migrate job (slice 02); the NATS
connection (slice 05); settings storage (slice 04; this slice reads seeded defaults from one
place); the edge's per-IP budget on `/actuator/health`
(`kelta-gateway/src/main/java/io/kelta/gateway/filter/IpRateLimitFilter.java:87`, an edge
rate-limit row); the edge's separate health listener for PROXY-protocol ports (slice 10, Q9).

### Terms

| Term | Meaning |
|---|---|
| service | One deployable unit: core, identity, edge, a first-party module. A crate exports one `Service` value. |
| binary | An executable. `kn-core` runs one service (split). `kn` runs several (all-in-one). |
| listener | One bound TCP socket that serves a router. |
| startup task | Work that must finish before the process is ready (DB reachable, schema at head, registries loaded, NATS subscribed). Retried with backoff. |
| background task | Long-running work after startup (outbox relay, consumers, schedulers). |
| health check | A probe of one dependency, shown only as part of the aggregate status. |
| bootstrap config | The values read from environment variables at startup. Everything else is a setting. |
| setting | A runtime value from the settings service (slice 04). |
| drain delay | Time after SIGTERM during which listeners still serve but readiness answers 503. |
| shutdown deadline | Total time from SIGTERM to exit, drain delay included. |

### Health endpoint contract

Paths stay as today (Q6). Every listener of the process serves them.

| Request | Not ready / failing | Ready / healthy |
|---|---|---|
| `GET /actuator/health/liveness` | — (never fails while the process serves HTTP) | `200 {"status":"UP"}` |
| `GET /actuator/health/readiness` | `503 {"status":"OUT_OF_SERVICE"}` before startup completes and during shutdown | `200 {"status":"UP"}` |
| `GET /actuator/health` | `503 {"status":"DOWN","groups":["liveness","readiness"]}` when any health check is DOWN or OUT_OF_SERVICE, or readiness is not UP | `200 {"status":"UP","groups":["liveness","readiness"]}` |
| `GET /actuator/health/<other>` | `404` | — |
| `GET /actuator/info` | — | `200 {"build":{"name":"<binary>","version":"<semver>"}}` (Q7) |
| Any other `/actuator/**` path | `404` | — |

Bodies are `application/json`. No body ever carries component names, URLs, versions of
dependencies or error text. Health routes need no token and ignore one if sent.

### Bootstrap config contract

| Variable | Required | Default | Format and check | Read by |
|---|---|---|---|---|
| `DATABASE_URL` | yes | — | libpq URI, scheme `postgres` or `postgresql`; host and database present; query parameters allowed (`sslmode`, …) | kn-db (slice 02) |
| `DATABASE_PASSWORD` | no | — | text; when set, replaces the URL's password | kn-db |
| `DATABASE_POOL_MAX` | no | `10` | integer 1–200 (Q3) | kn-db |
| `NATS_URL` | yes | — | one or more `nats://` / `tls://` URLs, comma-separated | kn-nats (slice 05) |
| `NATS_CREDS_FILE` | no | unset = no NATS authentication | path to a readable NATS credentials file (user JWT and NKey seed); the path is checked at startup, the contents are never printed (spec 05 Q12) | kn-nats (slice 05) |
| `KELTA_ENCRYPTION_KEY` | yes | — | Base64 that decodes to exactly 32 bytes | crypto (spike g) |
| `KELTA_MODULE_SIGNING_KEY` | no | blank | blank, or one or more PKCS#8 PEM P-256 private keys; blank = external modules cannot be installed | module host (Phase 4) |
| `SERVER_PORT` | no | `8080` | integer 1–65535 | kn-service |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | no | unset = no export | URL | kn-telemetry (Q8) |
| `OTEL_SERVICE_NAME` | no | the binary name | text | kn-telemetry (Q8) |
| `KN_LOG` | no | `info` | `tracing` EnvFilter syntax | kn-telemetry (Q8) |

No other environment variable changes behavior. A `KN_*` variable that is not in the
`kn-config` schema is an error (catches typos). The schema covers every kn service, so one env
file can serve the split and all-in-one topologies. `Debug` and `Display` of the config print
secrets as `<redacted>`.

### Process lifecycle contract

Startup, in order:

1. Parse arguments. Usage error → exit `2`.
2. Read and validate the bootstrap config. Collect **every** error, print one line per error
   naming the variable (never its value), exit `78`.
3. Start telemetry.
4. Bind every listener. Bind failure → exit `1`.
5. Serve: liveness answers 200; readiness answers 503.
6. Run every startup task concurrently. A failing task is retried with exponential backoff
   (start 1 s, cap 30 s) and logged; the process does not exit.
7. When every startup task has succeeded: start background tasks; readiness answers 200.

Shutdown, on the first SIGTERM or SIGINT:

1. Readiness answers 503. Listeners keep accepting for the drain delay (default 5 s).
2. Stop accepting connections. Close idle keep-alive connections. Let in-flight requests
   finish; responses on kept-alive connections carry `Connection: close`.
3. Cancel background tasks (`CancellationToken`) and await them (`JoinSet`).
4. Flush and close NATS (slice 05 plugs in here).
5. Close the DB pool (slice 02 plugs in here).
6. Flush telemetry.
7. Exit `0` if every step finished inside the shutdown deadline (default 30 s, drain delay
   included). Otherwise abort what is left and exit `1`.

A second SIGTERM or SIGINT during shutdown exits `1` at once (Q5). A critical background task
that ends or panics starts the same shutdown and the process exits `1`.

Exit codes: `0` clean; `1` fatal error or forced shutdown; `2` usage error; `78` bad bootstrap
config (`EX_CONFIG`).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | `GET /actuator/health/liveness` answers `200` `{"status":"UP"}` whenever the process serves HTTP. It never checks the database, NATS or any other dependency, so a dependency outage never restarts the pod. | `kelta-worker/src/main/resources/application.yml:361-368` (probes + `livenessState`); `homelab-argo/emf/worker-deployment.yaml:184-186`; `.claude/docs/ci-cd.md:183` (deploy smoke curls liveness) |
| R2 | `GET /actuator/health/readiness` answers a non-2xx status until required startup work has finished, then `200` `{"status":"UP"}`. | `kelta-gateway/src/main/resources/application.yml:247-256`; `kelta-gateway/src/main/java/io/kelta/gateway/health/RouteReadinessHealthIndicator.java:61-73`; `kelta-worker/src/main/java/io/kelta/worker/service/WorkerBootstrapService.java:64` |
| R3 | Readiness is one-way after startup. Once ready, a later database or NATS outage does not turn readiness back to non-2xx (only shutdown does). One dependency blip must not drain every pod at once. | `kelta-gateway/src/main/java/io/kelta/gateway/health/RouteReadinessHealthIndicator.java:30-33`; `.claude/docs/architecture.md:202-230`; worker readiness group holds `readinessState` only (`kelta-worker/src/main/resources/application.yml:353-368`) |
| R4 | `GET /actuator/health` answers `200` `{"status":"UP","groups":["liveness","readiness"]}` when everything is up, and `503` when any health check is DOWN or OUT_OF_SERVICE. NATS reconnecting counts as OUT_OF_SERVICE. | `kelta-worker/src/main/resources/application.yml:353-372`; `kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsHealthIndicator.java:20-36` |
| R5 | An anonymous health response carries no component details: no component names, URLs or error text. | `kelta-worker/src/main/resources/application.yml:360`; `kelta-auth/src/main/resources/application.yml:171`; `kelta-ai/src/main/resources/application.yml:59`; `kelta-mcp/src/main/resources/application.yml:32` (all `when-authorized`; the gateway is the exception, see C12) |
| R6 | Health endpoints need no token. A request that carries a valid bearer token also gets `2xx`. | `kelta-gateway/src/main/java/io/kelta/gateway/config/SecurityConfig.java:130`; `kelta-auth/src/main/java/io/kelta/auth/config/AuthorizationServerConfig.java:176-177`; `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/AuthFlowScenarioTest.java:44-56` |
| R7 | On the edge, every actuator path other than health and info is not public: an anonymous request gets a non-2xx status. | `kelta-gateway/src/main/java/io/kelta/gateway/config/SecurityConfig.java:109-131` |
| R8 | `GET /actuator/health/<unknown group>` answers `404`. A typo in a probe path fails loudly instead of reading as healthy. | Spring Boot actuator default for an unknown health group (`kelta-worker/src/main/resources/application.yml:353-368` enables only the two probe groups) |
| R9 | `GET /actuator/info` answers `200` with a JSON object and needs no token. | `kelta-gateway/src/main/java/io/kelta/gateway/config/SecurityConfig.java:130`; `kelta-worker/src/main/resources/application.yml:357`; `kelta-worker/pom.xml:346-351` (build info) |
| R10 | Health requests are not request-logged, not traced, need no tenant, and are not counted by tenant concurrency limits or request metrics. | `kelta-worker/src/main/resources/application.yml:305`; `kelta-worker/src/main/java/io/kelta/worker/filter/CallerContextFilter.java:87`; `kelta-worker/src/main/java/io/kelta/worker/filter/TenantConcurrencyFilter.java:44`; `kelta-worker/src/main/java/io/kelta/worker/filter/RequestMetricsFilter.java:34`; `kelta-worker/src/main/java/io/kelta/worker/filter/SpanBodyEnrichmentFilter.java:38` |
| R11 | Probes decide by HTTP status alone. Not ready must be a non-2xx status, because compose runs `wget -qO- …/readiness` and Kubernetes runs `httpGet`. | `docker-compose.yml:162`, `:224`, `:282-288`, `:349`; `homelab-argo/emf/worker-deployment.yaml:184-207` |
| R12 | On SIGTERM a service shuts down gracefully: it stops taking new work, lets in-flight requests finish within a bounded time, then exits. An accepted request is never cut off mid-response while time remains. | `kelta-worker/src/main/resources/application.yml:3`, `:58`; `kelta-ai/src/main/resources/application.yml:3`, `:37`; `kelta-mcp/src/main/resources/application.yml:3`, `:12` |
| R13 | Within 2 s of SIGTERM, readiness stops answering `200`, so the load balancer stops sending new traffic. | `homelab-argo/emf/worker-deployment.yaml:229-235` (preStop wait so endpoints are removed before the server stops); `kelta-worker/src/main/resources/application.yml:3` |
| R14 | Shutdown releases resources in order: HTTP intake stops, in-flight requests finish, background work is stopped and awaited, NATS subscriptions drain, then the NATS connection, then the DB pool closes. Nothing published by an in-flight request is lost to an early NATS close. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/FlowEngine.java:456-466`; `kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsSubscriptionManager.java:512-523`; `kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsConnectionManager.java:53-62` |
| R15 | Startup refuses a blank encryption key and a key that is not Base64 of exactly 32 bytes. The process exits non-zero before it serves anything. A blank key's error names `KELTA_ENCRYPTION_KEY`. | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/crypto/EncryptionAutoConfiguration.java:35-49`; `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/crypto/EncryptionService.java:30-37`; `kelta-worker/src/main/resources/application.yml:107-112` |
| R16 | No signing key or secret has a built-in default. A blank `KELTA_MODULE_SIGNING_KEY` is allowed and means external modules cannot be installed. | `kelta-worker/src/main/resources/application.yml:79-84`; `.claude/docs/concerns.md:972-974`; `kelta-worker/src/main/java/io/kelta/worker/module/ModuleAssertionSigner.java:76` |
| R17 | Bootstrap values that exist today keep their variable names and defaults: `NATS_URL`, `KELTA_ENCRYPTION_KEY`, `KELTA_MODULE_SIGNING_KEY`, `SERVER_PORT` (default `8080`). | `kelta-worker/src/main/resources/application.yml:2`, `:84`, `:110`, `:341` |
| R18 | CI has one required check, "Quality Gate". It is green only if every job that ran passed. A skipped job passes; a failed or cancelled job fails it. Jobs run only when their paths changed. | `.github/workflows/ci.yml:1975-2010`; `.claude/docs/ci-cd.md:14-19`, `:42` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | One typed bootstrap config (`kn_config::Bootstrap`), read once in `main()` before anything else. All errors are reported together, one line each, naming the variable and never its value; exit code `78`. Today a missing value surfaces as one Spring stack trace at a time, and the wrong-length key message does not name the variable (`EncryptionService.java:30-37`). | Operators: yes (message shape, exit code `78` instead of `1`) | ROADMAP rule 5; kn-dev CLAUDE.md rule 6 |
| C2 | Required values have no default: `DATABASE_URL`, `NATS_URL`, `KELTA_ENCRYPTION_KEY`. Today the database defaults to `jdbc:postgresql://localhost:5432/kelta` with user and password `kelta`, and NATS to `nats://localhost:4222` (`kelta-worker/src/main/resources/application.yml:12-14`, `:341`). | Operators: yes (a deployment that relied on the defaults refuses to start) | A silent localhost default hides a missing secret; rule 6 |
| C3 | Database variables: `DATABASE_URL` (libpq URI) and optional `DATABASE_PASSWORD` replace `SPRING_DATASOURCE_URL`, `SPRING_DATASOURCE_USERNAME`, `SPRING_DATASOURCE_PASSWORD`. Optional `DATABASE_POOL_MAX` replaces `DB_POOL_MAX`. | Operators: yes (compose and manifests change) | No JDBC; sqlx takes a libpq URI. A separate password keeps the URL non-secret. |
| C4 | No other environment variable is read. Every other reference property (`kelta-worker/src/main/resources/application.yml` and its siblings) becomes a setting in slice 04 or is dropped by the slice that ports it. A snapshot test pins the bootstrap schema: names, required flags, defaults. | Operators: yes | ROADMAP → Unified settings |
| C5 | Explicit wiring in `main()`: no DI container, no `inventory`, `linkme`, `ctor` or `#[distributed_slice]`, and no Cargo feature that changes wiring. `cargo-deny` bans the crates; a CI grep bans the attributes. | no | ROADMAP rule 5; rule 6; the reference's conditional beans froze at native build time (`CLAUDE.md:228-231`) |
| C6 | One axum `Router` per service, built by one function. An `insta` snapshot lists every route as `METHOD path`. A test fails on any wildcard or catch-all under `/api` that is not on an explicit allow-list. | no | Rule 7; the reference `/**` under `/api` was shadowed by `DynamicCollectionRouter` (CLAUDE.md pitfall) |
| C7 | A built-in drain delay replaces the preStop `sleep 5`: after SIGTERM, readiness answers `503` while listeners still serve for the drain delay (default 5 s). Today readiness stops answering at all (connection refused) and the pod relies on `/bin/sh -c sleep 5` (`homelab-argo/emf/worker-deployment.yaml:229-235`). | yes: readiness answers `503` during the drain, not connection refused | Distroless images have no shell for a preStop exec; the drain belongs to the process. Same order as spike i's reload model (flip readiness, wait for endpoints, drain; `spikes/i-pingora-edge/RESULT.md` §7 item 5), without the preStop hook |
| C8 | One shutdown deadline (default 30 s, drain delay included) replaces a 30 s per-phase budget plus unbounded destroy hooks. Today the worker can need preStop 5 s + 30 s phase + 30 s `FlowEngine` + 10 s NATS + 5 s per subscription, more than its 60 s grace (`homelab-argo/emf/worker-deployment.yaml:39`). Exit `0` when clean, `1` when forced. A second signal exits `1` at once. | Operators: yes (exit `0` instead of JVM `143`) | One budget below the pod grace period means the kubelet never SIGKILLs a pod mid-flush (Q12) |
| C9 | Readiness waits for every required startup task, retried with backoff. A failed task keeps the process not ready. Today the worker catches a failed bootstrap and becomes ready with no collections loaded (`kelta-worker/src/main/java/io/kelta/worker/service/WorkerBootstrapService.java:73-75`), and the gateway becomes ready even when its route fetch failed (`kelta-gateway/src/main/java/io/kelta/gateway/config/RouteInitializer.java:113-133`). | yes: a pod that cannot load its registry stays out of rotation instead of answering 404 | CLAUDE.md pitfall "Ready signals that lie"; reference bug |
| C10 | A dependency that is down at startup delays readiness; the process does not exit. Today a NATS outage at boot fails startup (`kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsConnectionManager.java:26-38`). | Operators: yes (no crash loop; the pod waits) | Start order stops mattering; a restart storm cannot amplify an outage |
| C11 | Health check rules: each check has a 2 s timeout, checks run concurrently, a timeout reports DOWN. Today `WorkerHealthIndicator` blocks up to 5 s inside the reactive gateway (`kelta-gateway/src/main/java/io/kelta/gateway/health/WorkerHealthIndicator.java:26-41`). | Latency only | Every remote call has an enforced timeout (rule 8) |
| C12 | No component details anywhere, with or without a token. The gateway's `show-details: always` (`kelta-gateway/src/main/resources/application.yml:246`) goes, and so does "details when authorized" on the other services. | yes: the edge health body shrinks to `status` + `groups` | Details leak internal URLs and error text to anyone on the network |
| C13 | No `/actuator/metrics`, `/actuator/prometheus` or any other actuator endpoint: `404`. Metrics leave over OTLP. Today the worker serves `/actuator/metrics` to anyone who can reach the pod (`kelta-worker/src/main/resources/application.yml:357`; `kelta-worker/src/main/java/io/kelta/worker/config/InternalEndpointSecurityConfig.java:96-102`). | yes (404 instead of 401 on the edge; 404 instead of 200 on core) | ROADMAP library picks: `opentelemetry-otlp` |
| C14 | Health and info bodies are always `application/json`. Today Spring answers `application/vnd.spring-boot.actuator.v3+json` unless the request asks for `application/json`. | Barely (content type) | One media type; nothing parses the vendor type |
| C15 | `/actuator/info` is public on every service with `{"build":{"name","version"}}`. Today it is public on the gateway and worker only; kelta-auth requires a session (`kelta-auth/src/main/java/io/kelta/auth/config/AuthorizationServerConfig.java:155-187`). | yes (identity's info becomes public) | One rule for every service (Q7) |
| C16 | One process-wide readiness. In the all-in-one binary every listener reports the same readiness, which is UP only when every service in the process is ready. | All-in-one only | A probe on any port tells the truth about the process |
| C17 | The split and all-in-one binaries are built from the same crates and the same `Service` values. Nothing else differs: no topology flag, no `cfg`. A test asserts the all-in-one service list equals the union of the split binaries' lists. | no | ROADMAP → Application architecture; kn-acceptance runs both topologies |
| C18 | A critical background task that ends or panics starts graceful shutdown with exit `1`, so the supervisor restarts the pod. A non-critical one is restarted with backoff and logged. | no | A dead relay or consumer must not leave a ready but idle pod |
| C19 | Subcommands replace profiles and toggles: `serve` (the default) and `migrate` (slice 02). `serve` never runs migrations. Today the migrate job is a Spring profile (`homelab-argo/emf/worker-migrate-job.yaml:29-31`) and compose makes the worker migrate on boot (`docker-compose.yml:178-183`, `SPRING_FLYWAY_ENABLED`). | Operators: yes | Explicit over clever; one schema writer |
| C20 | The CI template's gate reads every needed job's result generically, the change-detection job included. Today the gate's loop omits `changes` (`.github/workflows/ci.yml:1977` lists it in `needs`, `:1983` does not check it), so a failed `changes` job skips every job and the gate goes green. Every job and every network step has a timeout; today 8 of the 19 `ci.yml` jobs set `timeout-minutes`. | no | Reference bug; rule 8 applied to CI |
| C21 | Each HTTP listener's accept loop runs on a thread of its own (`Handle::block_on`), not on a runtime worker; connections are still served on the workers. On a worker, a handler that holds its thread (CPU work, a blocking call) also held the accept loop when the loop was woken onto that worker. New connections then waited in the kernel's accept queue until the handler yielded. Found on staging 2026-12-02: during a page's burst, kn-core's accept queue held up to 13 connections, taken one about every 70 ms, and the edge's requests waited up to 1.5 s before core's span started. | Latency only: a burst's new connections reach their handlers at once | The listener must keep accepting whatever a handler does; a slow handler slows only its own request |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| GraalVM native-image hints: `reflect-config.json`, `RuntimeHints` classes, build-time condition freezing | No reflection in Rust; wiring is explicit (C5) | `CLAUDE.md:228-231`; `kelta-gateway/src/main/resources/META-INF/native-image/` |
| `@ConditionalOnProperty` / `@ConditionalOnBean` gating | No conditional wiring (C5) | `CLAUDE.md` pitfalls on frozen conditions and `@ConditionalOnBean` |
| `MigrateShutdownRunner` (`System.exit(0)` because non-daemon threads block exit) | `kn-core migrate` returns from `main` (slice 02) | `kelta-worker/src/main/java/io/kelta/worker/runner/MigrateShutdownRunner.java:9-23` |
| `WorkerHealthIndicator` (gateway calls the worker's health, blocking) | Edge readiness depends on its own registry load (slice 10); a peer's health is not this process's health | `kelta-gateway/src/main/java/io/kelta/gateway/health/WorkerHealthIndicator.java:26-41` |
| Redis health indicator | Redis is dropped (spike h) | `kelta-gateway/src/main/resources/application.yml:257-259` |
| Mail health indicator in the aggregate | SMTP belongs to kn-notify; an SMTP outage is not a core health fact | `kelta-worker/src/main/resources/application.yml:370-371` |
| `spring.lifecycle.timeout-per-shutdown-phase` | One shutdown deadline (C8) | `kelta-worker/src/main/resources/application.yml:58` |
| preStop `sleep 5` hook | Built-in drain delay (C7) | `homelab-argo/emf/worker-deployment.yaml:229-235` |
| `SPRING_FLYWAY_ENABLED` compose override and `kelta.storage.schema-bootstrap.enabled` toggle | `migrate` is a subcommand (C19) | `docker-compose.yml:178-183`; `kelta-worker/src/main/resources/application.yml:308-313` |
| `/health` alias in the request-log exclude list | No such route exists; nothing to keep | `kelta-worker/src/main/resources/application.yml:305` |
| `TenantAwareDataSourcePostProcessor` (bean post-processor that wraps the `DataSource`) | Slice 02's `TenantTx` replaces it | `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/context/TenantAwareDataSourcePostProcessor.java:23-46` |

## 5. Decisions (were open questions)

Decided by Craig on 2026-10-31: every recommendation below is accepted as written.

- **Q1. Where do `kn-config` and `kn-service` live?** Every service (core, identity, edge,
  first-party modules) needs the bootstrap parser, health endpoints and shutdown runner.
  *Recommendation:* both in kn-sdk-rust next to `kn-db`, `kn-nats`, `kn-telemetry`. Add
  kn-sdk-rust to slice 01's Repos column in `specs/p1/README.md` (it lists only kn-core and
  kn-dev today).
- **Q2. Variable names, and spike i's JSON config.** Spike i's edge read one JSON blob,
  `KN_EDGE_CONFIG` (`spikes/i-pingora-edge/RESULT.md:90`). *Recommendation:* individual
  variables as in the contract above, today's names where one exists (R17). The edge (slice 10)
  adds its own variables to the same struct style; no JSON blob.
- **Q3. The ROADMAP bootstrap list is too short.** It names DB URL, NATS URL, master key and
  signing key (ROADMAP → Unified settings). The listen port, pool size and telemetry endpoint
  are needed before the settings service can be read, and the pool cannot be resized live (the
  ROADMAP says every setting is `restartRequired: false`). *Recommendation:* widen the ROADMAP
  wording to "values needed before the settings service is reachable" and allow the optional
  `SERVER_PORT`, `DATABASE_POOL_MAX` and `OTEL_*` values above.
- **Q4. Are the shutdown and health timings bootstrap values or settings?** Drain delay 5 s,
  shutdown deadline 30 s, health check timeout 2 s, startup backoff 1–30 s. *Recommendation:*
  settings with these seeded defaults (slice 04). Until slice 04 lands, the defaults live as
  constants in one `kn-service` module. The pod's grace period must stay above the deadline, so
  document the pairing next to the manifests.
- **Q5. Does a second signal force exit?** *Recommendation:* yes, exit `1` at once. It is what an
  operator expects from a second Ctrl-C in dev, and the kubelet sends only one SIGTERM.
- **Q6. Keep the `/actuator/*` paths?** *Recommendation:* yes. Kubernetes probes, compose
  healthchecks, the test harness and the deploy smoke all use them, and kn-acceptance runs the
  same files against both stacks. Add no `/healthz` alias.
- **Q7. What does `/actuator/info` return?** *Recommendation:* `{"build":{"name","version"}}`
  only: no commit hash, build time or dependency versions. It is public on every service.
  (spec 09a finding 24, kn-sdk-rust `v0.11.4`) A service may add a member next to `build`
  (`kn_service::InfoEntry`, `Service::info`), computed per request and never a secret; `build`
  is reserved and a duplicate key fails the process at start. kn-identity adds
  `identity.directLogin`.
- **Q8. Logging and telemetry configuration.** *Recommendation:* the standard
  `OTEL_EXPORTER_OTLP_ENDPOINT` and `OTEL_SERVICE_NAME` plus `KN_LOG`, parsed into the bootstrap
  struct (so a typo is an error, not silence). The log filter later becomes a setting; `KN_LOG`
  stays as a startup override.
- **Q9. A separate health listener.** Spike i serves edge health on a listener without the PROXY
  protocol (`spikes/i-pingora-edge/RESULT.md` §7 item 2). *Recommendation:* `kn-service` makes the
  health router mountable on any listener; the edge requests an extra health-only listener in
  slice 10 with its own variable. No new variable in this slice.
- **Q10. All-in-one listener layout.** *Recommendation:* the public listener binds
  `SERVER_PORT`. Services that only the edge calls bind loopback ephemeral ports in the
  all-in-one process, and `main()` hands their bound addresses to the edge. No extra variables.
  Until slice 10, the all-in-one binary serves the core service on `SERVER_PORT`. (slice p1/10
  wiring, 2026-11-01) Built: the edge holds `SERVER_PORT` (and `KN_EDGE_HEALTH_PORT`); core and
  identity serve one loopback listener on an ephemeral port, whose bound address `main()` hands
  to the edge and to identity (kn-dev `kn/src/serve.rs`).
- **Q11. The inventory row says "untestable".** `platform-ops.health-shutdown` has `tests: []`
  and the note "untestable: actuator/health endpoints are not extracted; covered by deploy smoke
  and the kill-mid-write check". Health and drain are black-box testable against kn-acceptance's
  compose stack (`acceptance-drafts/p1-01/`). *Recommendation:* once the drafts pass on today's
  stack, list them as the row's tests and drop the note.
- **Q12. Pod grace periods.** Today the worker has 60 s grace with a 5 s preStop; gateway, auth,
  ai and mcp have the 30 s default and no preStop, although their Spring budget alone is 30 s
  per phase plus destroy hooks. *Recommendation:* `terminationGracePeriodSeconds: 40` for every
  kn pod with the 30 s deadline, set in homelab-argo `kelta-next/`. The edge may need a longer
  deadline for long SSE streams (`spikes/i-pingora-edge/RESULT.md` §7 item 6); slice 10 raises
  its own setting and grace period together.
- **Q13. Who owns the CI template?** Phase 0 step 2 lists "org CI templates" in kn-dev; this
  slice lists "CI template" too. *Recommendation:* kn-dev holds the reusable workflow. This
  slice builds it if Phase 0 has not, and kn-core is its first caller.
- **Q14. Binary names.** *Recommendation:* `kn-core` for the split core binary, `kn` for the
  all-in-one binary. Images `kn-core` and `kn` in the Harbor project `kn`.

## 6. Test map

Black-box tests live in `acceptance-drafts/p1-01/` until kn-acceptance (Phase 0 step 5) adopts
them. None has run yet: running them on today's stack waits for the kn-acceptance compose file.
"new-stack only" marks a test that checks a deliberate change and is expected to fail on today's
stack.

| Rule | Test | Where |
|---|---|---|
| R1 | `health.spec.ts › liveness answers 200 UP` | `kn-acceptance` `platform/` (not yet run) |
| R1 | `kn_service::health::tests::liveness_never_runs_checks` | kn-sdk-rust unit |
| R2 | `health.spec.ts › readiness answers 200 UP on a started stack` | `kn-acceptance` `platform/` (not yet run) |
| R2 | `kn_service::health::tests::readiness_is_503_until_startup_tasks_finish` | kn-sdk-rust unit |
| R3 | `kn_service::health::tests::readiness_stays_up_when_a_check_fails_after_startup` | kn-sdk-rust unit |
| R4 | `health.spec.ts › aggregate health has status and both groups` | `kn-acceptance` `platform/` (not yet run) |
| R4 | `kn_service::health::tests::aggregate_maps_down_and_out_of_service_to_503` | kn-sdk-rust unit |
| R5 | `health.spec.ts › anonymous health carries no component details` | `kn-acceptance` `platform/` (not yet run; today's gateway exempted by `HEALTH_DETAILS_EXEMPT`) |
| R6 | `health.spec.ts › health answers 2xx with a bearer token` | `kn-acceptance` `platform/` (not yet run) |
| R7 | `health.spec.ts › other actuator endpoints are not public` | `kn-acceptance` `platform/` (not yet run; today's worker exempted by `ACTUATOR_OPEN_EXEMPT`) |
| R8 | `health.spec.ts › unknown health group answers 404` | `kn-acceptance` `platform/` (not yet run) |
| R9 | `health.spec.ts › info is public JSON` | `kn-acceptance` `platform/` (not yet run; today's auth exempted by `INFO_PRIVATE_EXEMPT`) |
| R10 | `kn_service::router::tests::health_routes_skip_tenant_logging_and_tracing_layers` | kn-sdk-rust unit (captures spans and log lines) |
| R11 | `shutdown-drain.sh › readiness stops answering 200 within 2 s` (judges the status code alone; a refused connection counts as not ready) + `readiness-startup.sh › readiness stays 503 while Postgres is down` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| R12 | `shutdown-drain.sh › accepted requests complete` and `› process exits within the deadline` | `kn-acceptance` `platform/` (not yet run) |
| R12 | `kn_service::shutdown::tests::in_flight_request_finishes_before_exit` (test-only slow route, loopback listener) | kn-sdk-rust unit |
| R13 | `shutdown-drain.sh › readiness stops answering 200 within 2 s` | `kn-acceptance` `platform/` (not yet run) |
| R14 | `kn_service::shutdown::tests::steps_run_in_order` (fake HTTP, background, NATS and DB steps record their order) | kn-sdk-rust unit |
| R15 | `bootstrap-refusal.sh › blank encryption key refuses start and names the variable` and `› malformed key refuses start without printing it` | `kn-acceptance` `platform/` (not yet run) |
| R15 | `kn_config::tests::encryption_key_must_be_32_bytes_base64` | kn-sdk-rust unit |
| R16 | `kn_config::tests::no_secret_has_a_default` + `kn_config::tests::blank_module_signing_key_disables_install` | kn-sdk-rust unit |
| R17 | `kn_config::tests::bootstrap_schema` (insta snapshot of names, required flags, defaults) | kn-sdk-rust unit |
| R18 | `ci-template-selftest.yml › gate fails when a job fails`, `› gate passes when jobs skip` | kn-dev workflow self-test |
| C1 | `bootstrap-refusal.sh › every config error is reported in one run with exit 78`, `› malformed key error names the variable`, `› secret values are never printed`, `› unknown KN_ variable is an error` (all new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C1 | `kn_config::tests::all_errors_reported_together`, `::secrets_redacted_in_debug_and_display`, `::unknown_kn_variable_is_an_error` | kn-sdk-rust unit |
| C2 | `bootstrap-refusal.sh › missing DATABASE_URL refuses start` (new-stack only) + `kn_config::tests::required_values_have_no_default` | `kn-acceptance` (not yet run); kn-sdk-rust unit |
| C3 | `kn_config::tests::database_password_overrides_url_password`, `::rejects_jdbc_urls` | kn-sdk-rust unit |
| C4 | `kn_config::tests::bootstrap_schema` (same snapshot as R17) | kn-sdk-rust unit |
| C5 | `cargo deny check bans` + CI grep for `#[ctor]`, `linkme`, `inventory::submit!`, `distributed_slice` | kn-core and kn-dev CI |
| C6 | `kn_core::routes::tests::route_table` (insta) + `::no_wildcard_under_api` | kn-core unit |
| C7 | `shutdown-drain.sh › readiness answers 503 during the drain delay` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C7 | `kn_service::shutdown::tests::listener_serves_during_drain_delay` (loopback listener) | kn-sdk-rust unit |
| C8 | `shutdown-drain.sh › exit code is 0` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C8 | `kn_service::shutdown::tests::deadline_forces_exit_1`, `::second_signal_exits_at_once` (in-process, signals from a channel) + `kn-core` `tests/process.rs › sigterm_drains_then_exits_0` (child process, real SIGTERM) | kn-sdk-rust unit; kn-core integration |
| C9 | `readiness-startup.sh › readiness stays 503 while Postgres is down` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C9 | `kn_service::startup::tests::failed_task_keeps_process_not_ready` | kn-sdk-rust unit |
| C10 | `readiness-startup.sh › liveness stays 200 and the process keeps running`, `› process keeps running and becomes ready when Postgres returns` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C10 | `kn_service::startup::tests::task_retries_with_backoff` | kn-sdk-rust unit (paused tokio clock) |
| C11 | `kn_service::health::tests::slow_check_reports_down_after_2s`, `::checks_run_concurrently` | kn-sdk-rust unit (paused tokio clock) |
| C12 | `health.spec.ts › anonymous health carries no component details` with no exemptions, and `› token does not reveal details` (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C13 | `health.spec.ts › other actuator endpoints are not public` with no exemptions (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C14 | `health.spec.ts › health is JSON` (portable with `Accept: application/json`; without the header new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C15 | `health.spec.ts › info is public JSON` with no exemptions (new-stack only) | `kn-acceptance` `platform/` (not yet run) |
| C16 | `kn::tests::every_listener_reports_process_readiness` | kn-dev integration |
| C17 | `kn::tests::all_in_one_runs_the_union_of_split_services` | kn-dev unit |
| C18 | `kn_service::tasks::tests::critical_task_exit_starts_shutdown_with_exit_1`, `::non_critical_task_restarts` | kn-sdk-rust unit |
| C19 | `kn_core::cli::tests::serve_is_default_and_never_migrates` (trybuild-free: asserts `serve` wiring has no migrator) | kn-core unit |

Changed while building (2026-10-31): the C8 deadline and second-signal tests run in-process with
signals from a channel, which tests the same `Process::run` code without a child process; a real
SIGTERM is covered once, end to end, by kn-core's child-process test. R12 and C7 are unit tests on
a loopback listener rather than separate integration tests.
| C20 | `ci-template-selftest.yml › gate fails when change detection fails`, `› every job has timeout-minutes` (actionlint + yq check) | kn-dev workflow self-test |
| C21 | `kn_service::process::tests::new_connections_are_accepted_while_handlers_block` (27 requests on new connections from another runtime while each handler blocks its worker; fails on the old accept loop) | kn-sdk-rust unit |

Totals: 18 rules, 21 changes, 49 test-map rows (22 name a kn-acceptance draft, 28 name an internal test; C2 names both).

## 7. Contracts touched

- `kn-protocol/openapi/health.yaml` (new): `GET /actuator/health`,
  `GET /actuator/health/liveness`, `GET /actuator/health/readiness`, `GET /actuator/info`.
  Schemas `HealthStatus` (`status`: `UP` | `DOWN` | `OUT_OF_SERVICE`; optional `groups`:
  string array) and `BuildInfo` (`build.name`, `build.version`). Every kn service includes
  this file.
- No events, no NATS subjects.
- Rust APIs in kn-sdk-rust (not `kn-protocol`, since they do not cross a process boundary):
  `kn_config::Bootstrap` and `kn_service::{Service, StartupTask, BackgroundTask, HealthCheck,
  run}`. Their public items get rustdoc and a semver check (`cargo-semver-checks`) in CI.

## 8. Docs to update

- kn-core `CLAUDE.md`: binaries and subcommands, where `main()` wires services, how to add a
  startup task, background task and health check, the route-table snapshot and how to accept a
  change (`cargo insta review`).
- kn-sdk-rust `CLAUDE.md` / README: `kn-config` (bootstrap contract table above) and
  `kn-service` (lifecycle contract above).
- kn-dev `CLAUDE.md`: the all-in-one binary, the CI template and its inputs.
- kn-dev `ROADMAP.md` → Unified settings: the widened bootstrap wording, if Q3 is accepted.
- `specs/p1/README.md`: slice 01 status and Repos column (Q1).
- `inventory/features.yaml` `platform-ops.health-shutdown`: tests list and note (Q11); status
  green when the acceptance drafts pass on both stacks.
- homelab-argo `kelta-next/`: probe paths, `terminationGracePeriodSeconds: 40`, no preStop hook
  (Q12).
- This status line.
