# kn-sdk-rust — agent guide

`kn-sdk-rust/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). The platform guide
is the root [`CLAUDE.md`](../CLAUDE.md): read it first. Git, CI and releases follow the root guide
and [`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to the SDK.
Paths below are relative to `kn-sdk-rust/` unless they start at the kn-dev root.

**Security paths** (`crates/kn-service/src/assertion.rs`, `crates/kn-service/src/internal.rs`,
`crates/kn-config/src/lib.rs`, `crates/kn-revocation/`, `crates/kn-egress/`, `crates/kn-sns/` (kn-dev spec p6/05 C17), `crates/kn-jose/` (among them `src/system_call.rs`, kn-dev spec p4/07 C9), `crates/kn-module/`, `crates/kn-routes/`, `crates/kn-js-engine/` and its build `scripts/build-wasm-guests.sh` (kn-dev spec p4/11); the list is the root `.github/security-paths.yaml`): human review; auto-merge waits for it:
the ruleset blocks the merge until a code owner approves (root `CLAUDE.md` rule 10).

**The mirror.** `kelta-io/kn-sdk-rust` is a read-only release mirror, written by the SDK release
(Releases, below) from `mirror/`'s templates. It takes no PRs: changes go to kn-dev.

## Package map

| Crate | Owns | Spec |
|---|---|---|
| `crates/kn-config` | `Bootstrap` (the environment variables every kn binary reads; `KN_INTERNAL_TOKEN`, `KN_ASSERTION_PUBLIC_KEYS`; no private key: `KELTA_MODULE_SIGNING_KEY` was removed, kn-dev spec p4/02 C1), `ServiceVars` (a service's own variables, declared as data), `Secret<T>`, `Live<T>` (a runtime setting read at each use), `SCHEMA` | p1/01, p1/04, p1/06 |
| `crates/kn-telemetry` | the global `tracing` subscriber (`init`: logs on stdout; `init_to(…, LogTarget::Stderr)`: `migrate`, whose stdout is for step reports); OTLP/HTTP span, metric and log export (`logs`: the `tracing` log bridge, a 2048-record queue that drops the oldest, `kn_telemetry_logs_dropped_total`, kn-dev spec p5/17 C6); `controls()` (`TelemetryControls`: the reloadable log filter and the live trace sample ratio); `tenant` (kn-dev spec p5/17 C1, C7, a security path: `record(&Span, tenant)` is the one way a signal gets its tenant, inherited by descendant spans (a span never entered too: `TenantSpanProcessor::on_start` gives it its parent's stamp) and events, exported as `kn.tenant.id` on spans and log records and as a member of the stdout JSON line; a second tenant in one span exports none and counts `kn_telemetry_tenant_conflicts_total`; the reserved names are stripped from any other field; `spawn_detached` starts long-lived work under a new root with no tenant; `tenant_event!` writes a tenant-visible log line, a literal message and `Visible` typed fields only); `set_remote_parent` (a W3C `traceparent` as a span's parent, before the span starts); feature `testing`: `testing::Traced`, finished spans in memory | p1/01, p1/03, p1/04, kn-dev p5/17 |
| `crates/kn-service` | `Service`, `Process`, `serve()`, `Service::trust_trace_context` (the edge's assertion keys: a request whose `Kn-Assertion` they sign joins its `traceparent`'s trace, checked by `AssertionKeys::signed_by_edge` when the span is made; the verified `tid` and `sub` stamp the request span through `kn_telemetry::tenant`; the request completion line is a `tenant_event!`, kn-dev spec p5/17 C3, C7), health routes, `Readiness`, `StartupTask`, `BackgroundTask`, `HealthCheck`, `ShutdownStep`, `InfoEntry` (`Service::info`: a service's live member of `/actuator/info`, never a secret), `Routes` (`method_not_allowed_fallback`, `route_layer`: middleware scoped to routes registered so far, preserving the table and JSON:API policies), `Service::fallback`, `body_limit` (`BodyLimit`, `PayloadTooLarge`: the live body limit on every service route, through `Service::body_limit` and `Service::payload_too_large`), `request_id` (`RequestId`: the `X-Request-Id` layer on every service route), `timings` (live through `Service::timings`), `is_internal_caller`, `TenantStatus` (`is_routable`: the one routable rule core and the edge share), `assertion` (`Verifier`, `AssertionKeys`, `Assertion`, `Amr` (`Oidc`, `Pat`, `Service`: a module's service principal, kn-dev spec p4/02 C23; a PAT rule binds `Service` too, written `amr != Some(Amr::Oidc)`), `Credential` (a `ws` handshake's `cexp`/`cjti`, spec p2/02), `Assertion::app` (`capp`: a connected app's client id, only with `amr` `app`, on a `credential-source` route, kn-dev spec p6/09 C2), `thumbprint`; feature `testing`: `testing::TestSigner`, `for_request`, `for_request_as` (a `pat` or `service` caller), `for_request_with_app`, `for_socket`), `Intake`/`IntakeContext` (a listener a service runs itself: kn-edge's Pingora loop), `serve_with`/`ServeOptions` (chosen listeners and worker threads); each HTTP listener's accept loop runs on its own `kn-http-accept` thread (`Handle::block_on`), so a handler that blocks its worker never holds new connections in the accept queue (spec p1/01 C21, `process::tests::new_connections_are_accepted_while_handlers_block`) | p1/01, p1/04, p1/06, p1/08, p1/10 |
| `crates/kn-db` | `Db`, `TenantTx`/`PlatformTx` (and their `TxId`), `begin_tenant_read` (the read snapshot), `CreateScope`, `TenantConn`/`PlatformConn`, `TenantId`/`TenantScope`/`SchemaName`, `Predicate`/`UserTable`, `DbError`, `DbOptions`, the view runtime's `ViewReadAuthority`/`ViewWriteAuthority` (made only from a `SecurityPreparationAuthority`: `READ COMMITTED`, read only or read write, global UI-input fence class `knui`, then tenant metadata, spec p2/29 annex §3), the config apply transaction (`SecurityPreparationAuthority::begin_apply`, `SecurityPreparingTx::narrow_for_apply`, `ExportSnapshotAuthority::begin_budgeted`, `ExportGuardMode::Share`, spec p2/31), `ddl` (`DdlSession` with `lock_public_targets`, `PUBLIC_DDL_LOCK_CLASS`/`PUBLIC_DDL_LOCK_KEY`, the closed `DdlOp` set including `CreateRangeKey`/`DropRangeKey` (kn-dev spec p2/48: `rk_<t>_<hash>` exclusion constraints, `RangeKind`, `DbError::ExclusionViolation` for `23P01`; `migrate` requires `btree_gist`), `ColumnType`, `names`), `policy` (`policy_expression`, the one `tenant_isolation` text in kn-dev spec p9/01 C6's init-plan form, and `PlatformTx::rewrite_tenant_isolation`), `org_tree` (`TenantTx::lock_org_tree` / `PlatformTx::lock_org_tree`: the tenant's tree lock, advisory class `ORG_TREE_LOCK_CLASS`, its own `lock_timeout` restored after the wait, `DbError::LockTimeout` past it; kn-dev spec p9/01 C3), `TenantTx::savepoint` / `release_savepoint` / `rollback_to_savepoint` (`Savepoint`, innermost first; a failed statement inside is undone too, kn-dev spec p3/06 C7) and `TenantTx::bound_statements` (each later statement's `statement_timeout` is the smaller of the transaction's limit and what is left until the bound, at least 1 ms: cancelled by the database as `StatementTimeout`, nothing dropped or poisoned, spec p3/06 C13), `Db::exclusively` (work over many transactions that one process at a time runs: an advisory lock held by a transaction on a connection outside the pool, through PgBouncer too; kn-dev spec p4/07 C27), `migrate` (the job and `check_schema`), `testing` (`TestDatabase::provision`; `provision_from_template` + `migrations_fingerprint`: a migrated template copied per test, below); `NodeBinding` and the tree policies of kn-dev spec p9/03 (below) | p1/02, p1/07, p1/08, p2/05, p2/29, p2/31, p3/06, p4/07, p9/01, p9/03 |
| `crates/kn-outbox` | `Outbox` (`enqueue`, `enqueue_platform`, `enqueue_platform_all` (one tenant's messages, in order, in a few statements), `commit`, `commit_all`/`commit_all_platform`: one transaction across two queues, waking each relay; `in_schema`/`connect_in`: a module's own outbox), `QueueSchema` (where the queue tables live: `core()` or `named(schema)`), `OutboxMessage`/`Subject`/`Headers`/`PartitionKey`/`EventScope`, `PendingReceipt`/`OutboxReceipt`, `Relay` (`oldest_age`: the queue head's age)/`RelaySettings`/`Publisher`, `dead` (`list`/`replay`/`discard` and their `*_in(schema)` forms), `Metrics` (attribute `outbox`: the schema), `testing` (DDL, `tables_sql_in`, `TestOutbox` and `module_outbox`, `check_queue_tables[_in]`, `catalog_exceptions[_in]`) | p1/05, p1/09b |
| `crates/kn-jobs` | the durable job queue (kn-dev spec p3/01 C1, C11, C12, C14): `JobQueue` (`core()`/`in_schema`; `enqueue(tx, &NodeContext, job)` in the write's `TenantTx`, `wake` after commit; `claim`: the one claim path, a `PlatformTx` `job-claim` under an advisory lock that returns only `ClaimedJob { tenant, id, node }`), `NodeContext`/`ContextCheck`/`EndReason`/`ContextError` (kn-dev spec p9/06, below), `NewJob`/`JobPolicy` (attempts, doubling backoff, timeout), `Workers` (`builder(db, queue, Live<WorkerSettings>, TenantScopes, TenantLimits).handle(kind, handler)`, `run(cancel)`, `run_once`), `Handler` (`run` → `Outcome::{Done, Retry}`; `give_up(job, tx, GiveUp::{TimedOut, Exhausted, Abandoned})`), `Job::complete` (the job ends in the handler's own transaction), `dead` (`list`/`replay`/`discard` of `job_queue_dead`, `PlatformTx` `job-dead`), `testing` (DDL, `TestQueue`, `check_queue_tables`, `catalog_exceptions`) | kn-dev p3/01 |
| `crates/kn-rate` | rate admission's shared mechanism: `gcra` (exact whole-nanosecond GCRA, `Rate`), `policy` (the strict budget readers, `rule_problems`, each policy's `revision()`), `keys` (which keys a bundle holds; `Cidr`, `ClientKey`), `wire` (the private admission contract). Pure: no I/O | kn-dev p2/18 |
| `crates/kn-nats` | `Nats` (connection, `Publisher` impl), `PlatformEvent`/`EventContext`, `streams` (`StreamDecl`, `CORE_STREAMS`, `provision`, `check`; `KELTA_RECORDS`' subjects `kelta.record.changed.>`, `kelta.record.purged.>`, `kelta.record.erased.>`, each a `Tenant` pattern (kn-dev spec p9/12 R54: an offboarding's `records.purged` and `records.erased`), so every consumer of it filters `changed` or what it takes, and `provision` adds a new subject to an existing stream in place; `audit`: `KN_AUDIT`'s no-expiry WorkQueue), `work` (`Work`, `WorkHandler`: an explicit-ack pull consumer with redelivery, nak delay, handler timeout and a dead letter on the last delivery, spec p1/05, p2/11), `buckets` (`KvDecl`, `KN_REVOCATIONS`, `CORE_BUCKETS`, `provision`, `check`), `Nats::connects` (changes on every reconnect), `check_tenant`, `Broadcast`, `StaleFilter`, `ConsumerMetrics`, `config` (`ConfigChanged`, `ConfigRegistry` (including atomic `observe_unseen` before an apply registers), `ConfigDelivery`, `ConfigDispatcher`, `ConfigSubscription::with_backstop`, `local_echo`; `ConfigReload`, `RELOAD_SUBJECT`, `reload_message`, `enqueue_reload`/`enqueue_platform_reload`: `kn.config.reload`, a `Reloaded` delivery to one collection's handlers, spec p2/41), `testing` (`NatsServer` (a container per test), `SharedNats` (one JetStream account of the host's shared server per test), `config_delivery`, `config_delivery_held_at`, `reloaded_delivery`, `requested_reload_delivery`) | p1/05, p1/04, p1/10, p2/41 |
| `crates/kn-jsonapi` | JSON:API 1.1 for every API route (agent guide rule 2): `negotiate` (`Policy`: families (number pages `page()` or cursor pages `cursor()`: `page[after]`, `page[size]`, kn-dev spec p5/08 C20), implementation parameters, `ext`; `check_accept` `406`, `check_content_type` `415`, `admit` `400`; `Negotiate`, the tower layer), `QueryParams` (the admitted parameters, an extractor), `document` (`Resource`, `Relationship`, `Identifier`, `Document`, `ErrorObject`/`Source`, `errors`, `render` (`render_owned` takes the document, so a large one is not copied), `Rendered`: the one renderer, `application/vnd.api+json` and `jsonapi.version` `1.1`), `links` (`LinkBuilder`: `/{slug}/api/…` percent-encoded, `page_links`, `page_meta`, `cursor_links`: `self`, `first` (`page[after]=`) and `next` only while a page follows), `check` (the document validator services use in tests) | p2/40 |
| `crates/kn-routes` | the edge route table (`RouteTable`, `Route`, `RoutesFile`, `Pattern`) and the one validator `kn migrate` and kn-edge share (`validate`, `ApiPrefixes`, `top_level_segments`, `custom_host_reserved_segments`; `Route::custom_hosts()` (`customHosts`: `tenant`, `shared`, `refresh`, `none`, kn-dev spec p9/10 R21) and the handler `custom-host`; a `ws` route is GET-only, a service target, auth `required`, cors `edge`, spec p2/02 E1; a `guest` route is `core`-owned, tenant-scoped, untagged `admin`, spec p2/25; an owner is a package name or `module:<moduleId>`, the only owner with a colon; the handler `module-routes`: at most one route, `tenant: true`, a path ending `/**`, kn-dev spec p4/06 C3, C9; the base `isolated-ui` (`Base::IsolatedUi`, the isolated host of `edge.isolated-ui.origin`, kn-dev spec p4/14 C3): a `core` route, `tenant: true`, methods `GET`/`HEAD` only, target `kn-core`, auth `public`, no `forwardCredentials`, cors `upstream`, kind `http`, profile `isolated-ui`; a module route is never on it); `module` (kn-dev spec p4/06 C1, C3, C4: `check`/`check_value` of a module version's `module-routes.json`, every `FileProblem` with kn-protocol's `constraint` and a JSON `pointer`; `ModuleRoutesFile`/`ModuleRoute`/`Access`; `compile(module_id, &file)`, the derived routes sorted by id: owner `module:<moduleId>`, target `kn-core`, cors `edge`, profile `module`, `readMs` `timeoutMs + 5000`, a stream's `idleMs` the maximum; `check_set` over a tenant's installs, in core's apply; `check_document` over the tenant document's flat `moduleRoutes`, in the edge; `find`: the best match for a path and method). `Service` names `kn-cli` (kn-cli's static files, kn-dev spec p5/19 C25), `kn-core`, `kn-identity`, `kn-notify` and `kn-shell`, and stays closed: a module route targets `kn-core`, and the edge has no module upstream (C12); `policies` (the route-check Cedar schema, a copy of kn-protocol's `cedar/edge-route.cedarschema`, and `compile`: strict validation; the `route` action's context `{amr}` (`oidc`, `pat` or `service`, spec p2/01, kn-dev spec p4/02): an evaluator must set it, or the request does not validate); `tree` (kn-dev spec p9/04 R9: `TreeTable::parse` of kn-protocol's `generated/tree-operations.json`, `scope_of`, `entry_of`, `entry_of_shape`, `Scope`; below) | p1/10, p2/01, p2/25, kn-dev p4/06, p4/14, p5/19, p9/04 |
| `crates/kn-audit` | audit events: `AuditEvent::builder`, `AuditEnvelope`, `details` (typed `details`, `problems_for(producer)` against the catalog), `catalog` (169 audit entries, kn-protocol's `schemas/events/event-types.v1.yaml` read through the link `catalog/event-types.v1.yaml`; the module entries of kn-dev spec p4/01 C20, p4/02 C16, C25, p4/03 C31 (`tenant-module.*`) and p4/04 C20, C31 (`tenant-module.degraded`, `.recovered`, `.settings-changed`; `vault-credential.read`'s module fields, C24); `audit.retention-applied`, kn-dev spec p3/04 C10; `config-git.push-requested`, `config-git.content-sent`, `config-git.pushed`, kn-dev spec p3/15 C14; `portal-signup.refused`, `portal-signup.completed`, `bot-challenge.failed` and the `clientId` of `claim-link.*` and `sign-in.succeeded` (with `headless`), kn-dev spec p5/11 C11; `FileEntry`'s `triggerable`, `read_permission` and `input_schema`, kn-dev spec p3/09 C2; `files.attachment.*`, kn-dev spec p6/04; `token.dpop-mismatch`, `device-session.revoked`, `user.signed-out-everywhere`, `device-authorization.approved`, `.denied`, kn-dev spec p8/03 R24; `org-node.provisioned`, `.offboarding-started`, `.offboarding-cancelled`, `.export-ready`, `.export-failed`, `.export-downloaded`, `.purge-scheduled`, `.purge-blocked`, `.purged` (triggerable), `.export-erased` and `user.anonymized`, kn-dev spec p9/12 R54), `digest`, `AuditQueue` with `enqueue` / `enqueue_decided` / `enqueue_platform` / `enqueue_intake`, `CapacityView` (lanes, storage states, member limit; memory only), `PendingStore`, `pending::PendingPass` over a `PassSource`, `receipts` (the lookup's wire form), `check_received` (the writer's semantic check), `testing` (pending DDL) | p2/11 |
| `crates/kn-egress` | the outbound guard for a destination a tenant chose (kn-dev spec p3/05 C18): `Egress::send(&Policy, Request, Limits)` (`https` only, no userinfo, `net.egress.allowed-ports`; one lookup through `Lookup`, every address checked as itself and, for IPv6, as the IPv4 it embeds, against `net.egress.denied-cidrs`, Teredo refused; an exact `host:port` of `net.egress.allowed-hosts` skips both checks; connects only to the checked addresses; no proxy, no redirect, no pooled connection; connect and total timeouts and the body cap), `Egress::send_streaming(&Policy, Request, StreamLimits)` (the same guard; answers at the response head within `head`; `Streamed::body` yields each chunk unbuffered and ends with one `Err` at the `idle` timeout between chunks, the optional `total` deadline or the `max_body` cap counted while streaming; a `Content-Length` over the cap is refused first) and `Egress::upgrade` (an HTTP/1.1 upgrade request under the same guard and address pinning, its TLS offering only `http/1.1` by ALPN so a destination that also speaks `h2` agrees on HTTP/1.1 while every other send offers none (`an_upgrade_negotiates_http1_with_a_server_offering_h2`): `Upgrade::Switched` gives the `101`'s raw headers and the connection as `UpgradedIo`, and the caller checks `Sec-WebSocket-Accept`, the subprotocol and extensions itself; any other status is `Upgrade::Answered`, a streamed answer; kn-dev spec p4/06 C14), `Egress::connect_tcp(&Policy, host, port, allowed_ports, deadline)` (a raw `TcpStream` for a protocol the HTTP client does not speak, a tenant's SMTP relay: the port in the caller's own list, one lookup, every address checked as `send` does, an exact `host:port` of `net.egress.allowed-hosts` skipping both checks, no proxy variable read, TLS left to the caller; kn-dev spec p5/12 C6), `Request::secret_header` and `Request::query_pair_secret` (a value held as a `Secret` until the request is sent, marked sensitive, never in `Debug`; kn-dev spec p6/10 C18), `EgressError::code` (the credential-test codes), `Policy`/`Cidr`, `Roots` (webpki plus `KN_TLS_EXTRA_CA_FILE`, `EXTRA_CA_VAR` for a service's `ServiceVars`; `client_config`, `extra` for another TLS stack). A security path (CODEOWNERS) | kn-dev p3/05, p4/06, p5/12 |
| `crates/kn-sns` | the Amazon SNS message verifier kn-notify's SES feedback route and kn-support's inbound route share (kn-dev spec p6/05 C17, p5/13 C14–C18): `Verifier::new(anchors, Fetch)` and `verify(&Policy, body) -> Result<Verified, Refusal>` (C14's steps in order: the shape (`Envelope::parse`, `Kind`), the topic pin, the signature version, the timestamp (`fresh`, `FUTURE_SKEW` 300 s), the certificate URL (`cert_url`: the `{region}` token, no other wildcard), then the certificate (one PEM, valid now, chaining to the caller's roots, RSA 2048–8192, a SAN of `Policy::cert_subjects`) and the signature (v1 SHA-1, v2 SHA-256); no fetch before the cheap checks pass); `Refusal::status` (`400`, `403`, `503`); `subscribe_url` (C18: a listed host, exactly one `Action=ConfirmSubscription` and this topic); `Certs`, the bounded cache (32 entries keyed by URL **and** subjects, single flight, at most 4 fetches and 1 per `Policy::scope`, a failed fetch remembered 60 s, the caller's cache seconds). Holds no settings and makes no network call: the caller passes its roots and its fetch (kn-notify through `net.egress.*`, kn-support through its own egress). A security path (CODEOWNERS) | kn-dev p5/13, p6/05 |
| `crates/kn-jose` | ES256 and RS256 JWS on `aws-lc-rs` for the calls the platform signs (kn-dev spec p4/02, p4/07): `SigningKey` (`generate`: a P-256 key and its PKCS#8 as `Secret<Vec<u8>>` to seal; `from_pkcs8`; the `kid` is the RFC 7638 thumbprint, derived from the private key), `jwk` (`PublicKey`, `KeySet`: M3's usable keys of a JWK set, 64 KiB cap, and the document core serves), `jws` (`decode`, `check_header`: `typ`, then `alg` `ES256` before any key lookup, no `crit`, a `kid`), `cache` (`JwksCache` over a `KeySource`, spec p1/10 → Keys: staleness, unknown-`kid` single flight at most once per `Intervals::min_refresh`, a failed fetch keeps the old set, `KeyLookup::Unavailable` `503`), `call` (`CallClaims::bind`/`sign`, `normalize_base_url`, `path_escapes`: C7–C10; `RouteClaim` (`key`, `url`, `client` on a public route), `CallSubject::route`, `is_route_path`, `CallClaims::route_matches_path`: the `route` claim of a route call, kn-dev spec p4/06 C14; a native module's base, kn-dev spec p4/07 C15: `native_base`/`native_module_id`/`is_native_base` (`kn-native://<module id>`), `native_request_url` (`htu`: the native base and what follows the native address), `CallClaims::bind_platform` (the one platform-scope call, `POST /credential-tests/{type}`: `scope: "platform"`, no `tenant_id`/`tenant_slug`, which are `Option`s), `USER_TYPE_SYSTEM`/`SOURCE_PORT`: a port call's `caller`), `verify` (`CallVerifier`: a module's M1–M12 and M14 in order (M14, kn-dev spec p4/06 C15: a `route` claim exactly on a call at or below `{base path}/routes`, after M12), `VerifiedCall::route`, `ReplayGuard` (async, boxed `AdmitFuture`, `admit -> Result<Admitted, Refused>`: `Seen` is M12's `401`, `Full` is `CallError::Unavailable` `503`; `MemoryReplayGuard::new(bound)`, default `DEFAULT_MAX_REPLAY_ENTRIES` 100000, evicts only expired entries, kn-dev spec p4/10 C10; `verify` and `verify_with` are async); a native base as the audience (kn-dev spec p4/07 C18): no `Kn-Access-Token` or `ath` (M10), then after M14 M13's claims part, `scope` only on a native credential test (`VerifiedCall::is_platform_scope`), the tenant claims everywhere else, a native `sub` its module id; tests run kn-protocol's `module-call-vectors.json`, vendored in `tests/fixtures/`), `grant` (core's principal grant request: `GrantClaims::sign`, `grant::verify` for kn-identity, C20), `system_call` (kn-dev spec p4/07 C9: the `Kn-System-Call` of core's `POST /internal/port-calls`, RS256 with kn-identity's access-token ring, `aud` the fixed `kn-internal://kn-core/internal/port-calls`; kn-identity signs with `SystemCallKey::from_pkcs1_der` and `system_call::sign` or `SystemCallClaims::bind`/`sign`; core checks S1–S9 with `SystemCallVerifier` (`admit`: S1, S2 before any key lookup; async `finish` and `verify_with`, answering `SystemCallError::{Refused, Unavailable}` (a full replay guard is `503`); `finish` with the key it found for `kid`, or `verify_with` an `RsaKeySet`; the `jti` in a `ReplayGuard`), answering `VerifiedSystemCall { sub, tenant_id, .. }`; tests run kn-protocol's `system-call-vectors.json`, vendored in `tests/fixtures/`, and reproduce its token byte for byte). A security path (CODEOWNERS) | kn-dev p4/02, p4/06, p4/07 |
| `crates/kn-extension` | the Rust guest SDK of the WIT world `kn:extension/write@1.0.0` (kn-dev spec p4/11): `Extension` (`before_save`, `before_delete`, `validate`, each with a default: allow, no problems), `export!`, `Write` (`before`/`after`/`settings` as `serde_json::Value`), `Problem`, `SaveVerdict`, `DeleteVerdict`, `records::get`/`find` and `ReadError`, `log`; wit-bindgen's output in `bindings` (the WIT is read in place: `wit/` is a link to kn-protocol's `wit/`). Its own version (`0.1.0`), not the workspace's (→ Guest crates). The conformance stubs `stub/` (`kn-extension-stub.wasm`) and `stub-net/` (`kn-extension-net.wasm`, imports `wasi:sockets`) are members too, built for `wasm32-wasip2` with the profile `wasm-guest` | kn-dev p4/11 |
| `crates/kn-js-engine` | kn's JavaScript engine, a workspace of its own: the guest (`wasm32-wasip1`, javy's QuickJS) that implements `kn:extension/js-engine@1.0.0` (`engine`: the runtime and its globals; `binding`: the `write` object and the verdict forms; `compile`: bytecode and the export list, read without running the bundle), and `host/` (`kn-js-engine-host`: the build tool, wizer then the preview1 reactor adapter, and a wasmtime test sandbox; `host/tests/` run the built engine and stubs). `BUILD.md` pins every build input, `kn-js-engine.wasm.sha256` is the committed digest. A security path (CODEOWNERS): kn-core vendors and runs the built component | kn-dev p4/11 |
| `crates/kn-module` | the module SDK (kn-dev spec p4/10; author's guide `crates/kn-module/README.md`): `ModuleConfig` (`from_env`: every `KN_MODULE_*` variable, an unknown one refused, C4), `Module::builder(config, VersionFiles)` with one `impl Builder` block per kind (`on_lifecycle`, `action`/`async_action` (`AsyncAnswer::accept`, `TaskHandle`), `job`, `subscription`, `port_op`, `route`/`sse`/`ws`, `health`; stores `install_store` (`FileInstallStore`), `tenant_check` (native), `answer_cache`, `replay_guard`) and `build()` → `Module` (`router`, `probe_router`, `serve`), refusing every handler/manifest mismatch (C5); the call pipeline (`router.rs`, C9: version files unsigned, `404`, body caps `413`, kn-jose `CallVerifier` `401`/`503`, M13 through the install store, then the `module.call` span's stamp: the call's `traceparent` as its parent, the verified tenant and a route call's `caller.sub`, kn-dev spec p5/17 C4; `idempotency::once`, the handler, `answer::capped`, one access log line); `Call<B>` (claims, `settings_as`, `deadline`, `platform()`: `PlatformClient`, the call's tenant and token, C24; `PlatformClient::request_answer`: one request's whole `Answer`, a `4xx` or `5xx` included, with the status, `ETag`, `Location` and `Content-Type`, under the same confinement, kn-dev spec p8/08 R15a); the in-flight limiter (`router.rs` `InFlight`, `InFlightLimits`, `Busy`, `Slot`; `Builder::in_flight`, `RouteInput::admit`: a per-process and a per-caller bound from a `watch` the module writes in its `ConfigChanged` handler, `429`/`503` with `Retry-After: 1` and the module's body, kn-dev spec p8/21 R11); `pack` (`VersionFiles`, `Packed`, `check_manifest`/`Source`; `kn-module-pack`; `package/**`, `ui/**`, `wasm/**`; bytes equal kn-protocol's `module-packages.mjs`, C6); `protocol` (typify types of the kn-protocol's contracts read in place through the links in `protocol/`: inbound lenient, outbound strict, C3); feature `testing` (`TestPlatform`, `SignedCall`, `Fault`: the kit's own signer and recording API, C26). A security path (CODEOWNERS) | kn-dev p4/10, p8/08, p8/21 |
| `crates/kn-conformance` | the conformance kit (kn-dev spec p4/10 C27–C31): `kn-conformance run` (plays the platform at `--listen` for `--issuer`, signs every call with an ephemeral key, runs the C30 checks in order, `--report` per kn-protocol `conformance-report.v1`, exit `0`/`1`/`2`; `--native <id>`; `--fixtures` `kn-conformance.json`, `conformance-fixtures.v1`) and `kn-conformance version <dir\|url>`; image `ghcr.io/kelta-io/kn-conformance` (`Images` workflow, on a `v*` tag); kn-dev's `module-conformance.yml` runs it. README lists the checks. The connector kit (kn-dev spec p10/16 R37, `kit/connector.rs`) runs when the module provides `<id>.connector`: `connector.envelope-validated`, `.idempotent-replay`, `.key-conflict`, `.error-names`, `.timeout-inside`, `.no-canary`, `.inbound-fields` (fixture `connector` in `conformance-fixtures.v1`; the effect count is read through the port op `effects`; inbound is read from `platform.records("connector-inbound")`). Module log lines are out of the kit's reach | kn-dev p4/10, p10/16 |
| `crates/kn-module-stub` | the stub module (kn-dev spec p4/10 C33, C34; not published): every capability once, each handler recording its call through the platform API; two versions (`version/`, and the wasm-only `version-wasm/` at `/wasm/kn-module.json` with no `baseUrl`, where p4/11's component goes under `wasm/`); `kn-conformance.json`; image `ghcr.io/kelta-io/kn-module-stub` (`Images` workflow). It also provides `conformance-stub.connector` (ops `call` for `charge`, and `effects`; an in-memory vendor, one effect per idempotency key; setting `connector` names the connector it reports for). The gate's module cases and the kit's own test run against it | kn-dev p4/10 |
| `crates/kn-revocation` | revocation markers in `KN_REVOCATIONS` (`Marker`, `jwt_key`, `pat_key`, `pat_id_key`: `pid.<id>`, kn-dev spec p5/01 C15); the writer (`enqueue_access_revoked` on the revoker's own outbox in the revoking `TenantTx`, `access_revoked_message`, `marker_ttl`: max(1, ceil(exp + 120 s − db now)) s, capped at `max_age`; `enqueue_pat_revoked` / `pat_revoked_message` for `pat.<sha256>` with the PAT's `expiresAt`, spec p2/01; `sha256_hex`); the edge's `RevocationView` (`replay`, then `Follower::run`; entries end at `expiresAtMs` on the edge's clock; `staleness`). A security path (CODEOWNERS) | p1/09b, p1/10 |
| `crates/kn-settings` | `Settings` (registry, tenant snapshot cache, `apply` config handler, `load`), `View` (`get`, `effective`, `chain`, `tier`), `Registry`, `Definition` (`guard`: a PAT may not write the setting, spec p2/31 R49; `local`: the values stay in their environment, in no tree, export or plan, kn-dev spec p3/15 C2), `TenantSnapshot` (with `nodes`: every org node's values, kn-dev spec p9/08 R8), the layers wire types, `LayerSource`, `HttpLayers` (client of core's `/internal/settings/layers`), `testing` (`StaticLayers`). Kn-dev spec p9/08 (0.46.0): `Scope::OrgNode` (`org-node`) between profile and tenant in `RESOLUTION_ORDER`; `allowedScopes` drops a scope this build does not know (C1); `View::with_nodes(path)` resolves through a caller's node path, nearest first; `Source::OrgNode(id)`, and `SourceDoc::own` hides the node's id from the caller | p1/04, p9/08 |

## Idioms

- **No new environment variables.** A value a binary needs before the settings service is
  reachable goes into `kn-config` `SCHEMA` plus its parser, its tests and the snapshot, and the
  spec that wants it says why. Everything else is a setting. A value only one service reads
  (kn-identity's issuer and keys) stays in that service: its crate exports a
  `kn_config::ServiceVars` declaration, tests it with `kn_config::check_declared`, and `main()`
  passes the declarations of the services it runs to `Bootstrap::from_env_with`,
  `DatabaseBootstrap::from_env_with`, `kn_service::read_bootstrap_with` and
  `kn_db::migrate::main_with_declared`. kn-config keeps no list of them; an undeclared `KN_*`
  variable is still refused as a typo.
- **Secrets are `Secret<T>`** (no `Serialize`, redacted `Debug`). A URL that can carry a
  password is a `RedactedUrl`. Config errors name the variable and never print the value.
- **Explicit wiring.** A service crate exports one function that returns its `Service`. Nothing
  registers itself: no `inventory`, `linkme`, `ctor`, `#[distributed_slice]`, no Cargo feature
  that changes wiring. `deny.toml` bans the crates; CI greps for the attributes.
- **API routes are JSON:API routes** (spec p2/40). Every route under `/api` (and each other
  JSON:API path, kn-identity's) is added with `Routes::get_api/post_api/patch_api/delete_api`
  and a `const` `kn_jsonapi::Policy`; the route's `Negotiate` layer answers `406`, `415` and
  `400` before the handler, which takes `kn_jsonapi::QueryParams`. A service's route-table test
  calls `check_api_routes_have_a_policy`. Answers go through `kn_jsonapi::Rendered`.
- **Routes through `Routes`.** Add routes with `Routes::get/post/put/patch/delete/options` so the table
  can be snapshot-tested; no catch-all under `/api` (`check_no_wildcard_under_api`). An
  unmatched path is the first service's `Service::fallback`, a wrong method its routes'
  `method_not_allowed_fallback` (call it after the last route). Every service route and the
  fallback run inside the request-id layer: take `RequestId` as an extractor, never read the
  header (spec p1/08 C4).
- **Body limits are live** (spec p1/10 X13). axum's fixed `DefaultBodyLimit` (2 MiB) is off on
  every service route; never set it on a route. The process bounds every body at the first
  service's `Service::body_limit` (a `Live<u64>`, or `BodyLimit::per_request` when the limit
  depends on the request; default `body_limit::MAX_BODY_BYTES`, 10 MiB): a `Content-Length` over
  it is refused before the route runs, a streamed body as soon as it passes it. The answer is
  the first service's `Service::payload_too_large` handler (core's `PAYLOAD_TOO_LARGE`
  envelope; it takes `PayloadTooLarge` for the limit), else a bare `413`.
- **Collation `C`** (spec p1/08 X10). `migrate`'s role-contract check and `serve`'s schema check
  refuse a database whose collation or ctype is not `C`; `TestDatabase::provision` refuses a
  test cluster that is not (`scripts/test-db.sh up` at the kn-dev root makes one).
- **Knobs are settings, read live.** A library that takes a runtime knob takes it as
  `impl Into<kn_config::Live<T>>` and reads it at each use (`RelaySettings`,
  `BroadcastSettings`, `Timings`, `TxTimeouts`); a fixed value converts with `.into()`. Only
  the service's `main()` builds a `Live` from `kn_settings::Settings`, so no library depends on
  kn-settings. `kn_service::timings` keeps the seeded defaults.
- **Settings (kn-settings).** Bind `Settings::apply` to every name in `CONFIG_NAMES` on the
  config dispatcher, subscribe (with `with_backstop`), then `load()` in a startup task. Read
  platform knobs with `settings.platform()`, a tenant's with `settings.tenant(id).await` (or
  the memory-only `cached_tenant`). Only `apply` and the read-through tenant load change the
  caches (agent guide rule 3; `tests/ui/fail/request_code_cannot_mutate.rs`). kn-edge and
  kn-identity load with `HttpLayers` (bootstrap `KN_CORE_URL` and `KN_INTERNAL_TOKEN`, their
  own prefixes) and resolve with the same code as core. A warm lookup stays under 2 µs p99
  (`bench::resolve_warm`, gated in release builds).
- **A burst of platform settings events costs one reload, not one each.** `Broadcast` stamps
  every message with the instant this process held it: when it hands one out, it also takes
  every message already buffered, stamped then (`Broadcast::next_stamped`, `run_stamped`;
  `ConfigDelivery::received_at`). `Settings::apply` skips a `setting-definitions` or
  `setting-platform-values` event held before its newest successful registry read started: the
  event was published after its write committed, so that read saw it. A fresh `kn migrate`
  leaves one event per definition (about 250); before this every follower in `kn serve` ran one
  full `/internal/settings/layers` read per event, which starved a loaded CI node until its
  internal calls timed out (`503`, kn-identity `Unavailable`). `tiers` events and deliveries
  with no instant (local echo, tests) always reload. Tests:
  `cache::a_platform_event_held_before_a_registry_read_is_skipped`,
  `it::messages_already_held_are_stamped_when_the_first_is_taken`. `Broadcast::next_held` hands
  out only a delivery already here (taken ahead or buffered by the client, or a pending
  `Reloaded`) and `None` otherwise, never waiting: core's realtime hub batches the record events
  queued behind the one it handles (kn-dev spec p9/05 R19 → Batching;
  `it::next_held_takes_only_what_is_here`).
  A caller's context (spec p2/23): `View::with_profile` reads that profile's values from the
  tenant snapshot; `View::with_user` takes the values the caller read in its transaction, and
  nothing caches them. The layers wire stays scope `tenant`: `to_layer` leaves profile values out.
- **Internal calls** carry `Authorization: Bearer <KN_INTERNAL_TOKEN>`; an `/internal/**`
  handler calls `kn_service::is_internal_caller` first.
- **The caller comes only from `Kn-Assertion`** (spec p1/06 C22). A service builds one
  `kn_service::assertion::Verifier` in `main()` from
  `AssertionKeys::from_pems(&bootstrap.assertion_public_keys)` and its own name as the audience,
  and calls `verify(headers, method, original_uri)` on every edge-forwarded route (health and
  `/internal/**` excepted). Never read `X-User-*`, `X-Tenant-*` or any other identity header;
  no assertion means 401, never "internal". `htu` is compared with the path and query exactly,
  so pass axum's `OriginalUri` under a nested router. Tests sign with
  `assertion::testing::TestSigner` (dev-dependency feature `testing`) and list its
  `public_key_pem()` in `KN_ASSERTION_PUBLIC_KEYS` or pass its `keys()`.
- **Assertion key rotation**, in this order: list the new public key in every service's
  `KN_ASSERTION_PUBLIC_KEYS` and roll them out; switch the edge's signing key; remove the old
  public key. The `kid` is the RFC 7638 thumbprint, so nothing else is configured.
- **tokio has no cap.** kn-edge's Pingora fork carries the tokio 1.54 fix (spec p1/10 → Pingora
  M1); libraries keep `tokio = "1.48"`.
- **Buckets are declared like streams.** A KV bucket is a `kn_nats::buckets::KvDecl` const with its
  values fixed in code; `kn-core migrate` provisions `CORE_BUCKETS`, `serve` only checks them.
- **Route rules live in `kn-routes`.** A new route rule goes into `validate` with a case in
  `tests/it.rs`; `kn migrate` and the edge then refuse the same tables. Copy kn-protocol's
  `cedar/edge-route.cedarschema` and the package `routes.json` fixtures when they change.
  A module's routes are checked by `kn_routes::module` (kn-dev spec p4/06): its vectors are
  kn-protocol's `schemas/module/examples/module-routes/`, copied whole to
  `crates/kn-routes/tests/module-routes/` (each invalid file has exactly the problem
  `expectations.json` names; each valid file compiles to the routes it lists). Copy them again
  when they change. A module declares nothing the platform derives: a new derived field goes
  into `compile` and `check_set`'s shape check together.
- **Every statement in a `TenantTx` or `PlatformTx`.** `Db` never hands out its pool; the only
  `Executor`s are `TenantConn`/`PlatformConn` from `tx.conn()`. The trybuild fixtures in
  `crates/kn-db/tests/ui` pin that; add one when a new type must not cross. Regenerate the
  `.stderr` files with `TRYBUILD=overwrite` after a toolchain bump, and read the diff.
- **Tenant SQL stays in kn-db.** `AssertSqlSafe`, `set_config`, `app.current_tenant_id`, `app.current_org_node` and
  `SET ROLE` appear only under `crates/kn-db` (CI's sql guard, `sql-guard-allow: crates/kn-db`).
  Interpolate only validated values (`TenantId`, `SchemaName`, numbers, constants).
- **DDL only through `TenantTx::ddl`** (spec p1/07 Q4). The session is one of two scoped
  elevations (the other is the root binding's `kn_org_root`, kn-dev spec p9/03 R3): `SET LOCAL ROLE kn_platform` for the session, the tenant's advisory lock, only the
  transaction's own data schema, only the closed `DdlOp` set rendered here (`ddl::render`). No
  DML and no free SQL in a session; `finish()` gives the app role back, and a session dropped
  unfinished poisons the transaction (every statement and the commit fail). A new op is a new
  `DdlOp` variant with a `render` case, a `ddl::tests` case and an integration test.
  The ops: `CreateSchema`, `CreateTable` (with its creation-order index `co_<t>` on
  `(tenant_id, created_at, id)`, `names::creation_order`, kn-dev spec ops/db-query-load B1),
  `CreateCreationOrderIndex` (reconcile's op for a table without it, B2), `AddSystemColumn`, `AddKey`, `AddColumn` (a
  `ColumnType`: the Phase 1 types, native `TextArray` (`text[]`, p2/15) and `Numeric { precision, scale }`, `numeric(p,s)` with precision
  1–38 and scale 0–precision, spec p2/05), `DropColumn`, `RenameColumn` (kn-dev spec
  ops/ui-portability R31: a converted column replaces the old one), `AddReference`, `CreateIndex`/`DropIndex`
  (`ix_<t>_<c>`, `uq_<t>_<c>`), `CreateUniqueKey`/`DropUniqueKey` (1–31 field or audit columns,
  index `uc_<t>_<h>` on `(tenant_id, <columns>)`, spec p2/05 D6), `DropTable`, `EnableRls`,
  `CreatePolicy`, `LockTableShare` (spec p2/27: `LOCK TABLE … IN SHARE MODE`, held to the transaction's end),
  and kn-dev spec p9/11's meters: `AddNodeMeter`/`DropNodeMeter` (the three statement triggers
  `NODE_METER_TRIGGERS` that run core's `public.kn_node_meter()`) and `RebuildNodeMeter { table,
  meter: Meter::{NodeQuota, MemberQuota}(id), fill }` (empties one quota's counter rows for the
  session's tenant and, with `fill`, recounts them from the table: the one fixed DML a session
  renders, R10), and `RebuildSeatMeters` (locks `org_assignment` and `platform_user` in `SHARE`
  mode and recounts the session's tenant's `seats` and `portal-seats` rows from them, R2, R10).
  Object names come from `ddl::names` (`names::unique_key(table, columns)` for a
  `uc_` index): callers compute a name from the definition to find an object or map a `23505`,
  never parse one.
  The template's keys (`TableKey::ALL`) are `pk_<t>`, `tk_<t>` and `ck_<t>_tenant`, a constant
  `CHECK (tenant_id = '<tenant id>'::uuid)` rendered from the session's own tenant
  (`ddl::render(&TenantScope, …)`); a user table has **no foreign key to `public.tenant`** (spec
  p2/12: that key made every `DROP` wait for every tenant's writes). A catalog's check
  expression (`CatalogConstraint::expression`) compares with `ddl::tenant_check_expression`.
- **One message per `begin_*`.** Both `BEGIN` messages are in the README and pinned by
  `begin_is_one_message`; every setting in them is transaction-local (`set_config(…, true)`,
  `SET LOCAL`). Never add a session-level `SET`. A `TenantTx`'s message sets
  `app.current_org_node` too, and at the root `SET LOCAL ROLE kn_org_root` (kn-dev spec p9/03 R1, R3).
- **Schema conventions** (spec 02 → Schema conventions) are checked by
  `kn_db::testing::check_catalog` over a list of schemas (`public`, and a tenant's data schema
  for user tables, named `<schema>.<table>`); a new rule goes there with a case in
  `check_catalog_names_every_violation`. Convention 2 includes `UNIQUE (tenant_id, id)` on every
  tenant table keyed by `id` (spec p1/07 Q8). A `public` tenant table has its foreign key
  `tenant_id → tenant (id) ON DELETE RESTRICT`, as does one in a module's own schema
  (`identity`); a data schema's table (a schema named `t_<tenant id hex>`) has none, and one `CHECK` equal to `ddl::tenant_check_expression` of that schema's tenant (spec
  p2/12). kn-db holds no table list: a deliberate exception is an
  `Exception` (table, convention, reason) that the owning repo passes in.
- **Timeouts come from `TxTimeouts`**, asked at every `BEGIN`; never fix them at connect.
- **Steps open their own transactions.** A `migrate::Step` gets `&Db`: `PlatformTx`s, or one
  `TenantTx` per tenant for per-tenant work under RLS (spec p1/02 §9, Q9). Keep it rerunnable;
  its stdout report lines carry `"step"`.
- **Publish an event only through the outbox.** Enqueue it in the write's own transaction
  (`outbox.enqueue(&mut tenant_tx, msg)`, or `enqueue_platform` with an explicit `EventScope`)
  and commit with `outbox.commit(tx, pending)`; the `OutboxReceipt` it returns is the only proof
  of a committed event (`local_echo` takes one). Never publish to a stream subject with the NATS
  client: the relay is the only publisher. The message id is the envelope's `eventId`.
- **Add a stream** by declaring a `StreamDecl` constant (subjects, the tenancy of each pattern,
  max age, duplicate window ≥ 2 min) in the crate that owns it and adding it to that service's
  `migrate` step list; `migrate` provisions it and `serve` checks it. Nothing creates streams at
  `serve` time.
- **Consumers.** Broadcast (every process, no acks, `Reloaded` after a recreate) for caches and
  registries; the work consumer (durable, one process per message) comes with its first user
  (spec 05 Q11). Every consumer runs `check_tenant` before its handler.
- **Queue SQL is static.** kn-outbox's SQL never binds a tenant itself: the tenant comes from the
  `TenantTx`, and the relay works in one labelled `PlatformTx` (`outbox-relay`). Its DDL with
  policies lives in `.sql` files (`include_str!`), out of the SQL guard's reach in `.rs` files.
  A module that keeps its own outbox (kn-identity's revocation markers, spec p1/09b X3) names
  its schema with `QueueSchema::named`: each schema's statements are rendered once from a
  validated `SchemaName` and kept as `&'static str` for the process, so no `AssertSqlSafe` is
  needed and nothing else is interpolated. Its migration writes the same DDL into its schema;
  `testing::check_queue_tables_in` and `catalog_exceptions_in` check it. kn-jobs follows the
  same rule: `sql/jobs.sql`, statements rendered once per schema, every `TenantTx` statement
  names its tenant (`tenant_id = $2`); only the claim and the move to `job_queue_dead` run in a
  labelled `PlatformTx` (`job-claim`, `job-dead`).
- **`testing` is a dev-dependency feature.** `predicate_only_tx` opens a tenant transaction with
  RLS off, and `TestSigner` signs assertions any verifier listing its key accepts; nothing
  outside tests may enable it.

## Pitfalls

- **Publishing outside the outbox.** A direct `jetstream.publish` after commit loses the event on
  a crash, a full buffer or a failed async publish (today's Kelta). Enqueue and commit instead.
- **A core subscription on a stream subject.** It receives re-published duplicates and misses
  everything while disconnected (spike h). Consume a stream with `Broadcast` (or the work
  consumer), never `client.subscribe` on its subjects; tests may use one as a reader only.

## Tests

Run cargo from the kn-dev root, one crate at a time (`-p <crate>`), never the whole workspace
locally: `python3 scripts/affected.py --base origin/main` prints what a change affects. CI runs the
SDK as the `sdk` test shard of the root `.github/workflows/ci.yml`. kn-db's integration tests
(`crates/kn-db/src/tests.rs`) need Postgres and PgBouncer: `eval "$(scripts/test-db.sh up)"` at the
kn-dev root first. Each test gets
its own `#[sqlx::test(migrations = false)]` database, provisioned by
`kn_db::testing::TestDatabase`. Unit tests sit next to the code (`#[cfg(test)] mod tests`);
`kn_service::testing::TestProcess` runs a `Process` on a loopback port with a signal channel.
Time-based tests use `#[tokio::test(start_paused = true)]` where no socket is involved.
The spec 01 test map names each test; keep the names when moving code.

kn-outbox's integration tests (`crates/kn-outbox/tests/it.rs`) use `TestOutbox` and a publisher
double, or a real NATS server; kn-nats' tests start `NatsServer` (Docker, `nats-server -js`,
published on the network gateway like the CI databases, or on 127.0.0.1 when the daemon
cannot bind the gateway: Docker Desktop, `testing::publish_host`). kn-outbox's dev-dependency on kn-nats
is a cycle Cargo allows. `tests/crash.rs` is the crash suite (spec p1/05 C1–C3): `#[ignore]`, so
pull requests skip it. The root `.github/workflows/nightly.yml` runs it every night at 03:37 UTC
and on demand (`gh workflow run nightly.yml`): it runs every test of the workspace, the ignored
ones too, and the root `.config/nextest.toml` runs each crash scenario alone. Locally,
after `test-db.sh up`: `cargo nextest run -p kn-outbox --test crash --run-ignored only`. Its child
processes are the test binary itself (`KN_OUTBOX_CRASH_ROLE`). A new `#[ignore]`d test runs in
the nightly job too. The queue tables' shape is the insta snapshot
`it__queue_tables.snap`, which `testing::check_queue_tables` also reads: a DDL change updates
the snapshot (review it) and kn-core's migration together.

kn-jobs' integration tests (`crates/kn-jobs/tests/it.rs`, test-db only) use `TestQueue`; the
spec p3/01 test map names them `claim::…`, `lease::…`, `retry::…`, `timeout::…` and
`fairness::…`. Its tables' shape is `it__schema__queue_tables.snap`, read the same way by
`kn_jobs::testing::check_queue_tables`.

Timing tests (`lag_p99_at_1k_per_second`, `new_connections_are_accepted_while_handlers_block`)
run alone: the root `.config/nextest.toml` gives them every test thread. A new timing test joins
that filter **and** the same override in `mirror/nextest.toml`: CI's `SDK mirror` job runs the
export with the mirror's config, not the root's (CI, 2026-12-04: the accept test had only the
root override and failed there).

## Fast test fixtures

Two per-test costs dominate a consumer's suite: migrating a fresh database, and a NATS
container. Both have an opt-in shared form; `provision` and `NatsServer::start` are unchanged.
Either way the database is dropped, sessions and all, with the last `TestDatabase` handle: a
fixture keeps one for as long as its pools are used, and one that returns only a `Db` finds its
connections closed. A panicking test keeps its database. The drop blocks the test's thread (10 s at
most), so keep the handles while another task of the test is still connecting.

**A migrated template database** (`kn_db::testing::TestDatabase::provision_from_template`). The
first test on a Postgres server runs the `build` closure once, under a server-wide advisory
lock (on the `DATABASE_URL` database), on a template named from the fingerprint; every test
then gets its `sqlx::test` database as `CREATE DATABASE … TEMPLATE …`, a file copy. A build that
panics leaves no template. The fingerprint must change when the build's result would: use
`migrations_fingerprint(&sets, env!("CARGO_PKG_VERSION"))`; `TestDatabase::drop_templates`
clears stale ones. Copies of one template share its app role (migrations grant default
privileges to `session_user` by name), so a test must not alter that role. In kn-core:

```rust
pub(crate) async fn migrated(pool: PgPoolOptions, connect: PgConnectOptions) -> TestDatabase {
    let sets = [crate::schema::migrations()];
    let fingerprint = kn_db::testing::migrations_fingerprint(&sets, env!("CARGO_PKG_VERSION"));
    TestDatabase::provision_from_template(pool, connect, &fingerprint, async |tdb| migrate(tdb).await).await
}
```

**A shared NATS server** (`kn_nats::testing::SharedNats::acquire().await`). One container per
host and image (named from the hostname, labelled, on the fixture bridge), 128 JetStream
accounts `s0`…`s127`. A test leases an account (a file lock in the temp directory, so it holds
across nextest's process-per-test) and the account is emptied at the lease: core's streams and
buckets keep their real names and nothing leaks between tests. `url()`/`config()` carry the
account's user and password in the URL; `Nats::connect` authenticates with a URL's userinfo
when there is no creds file. No `stop`/`kill`/`restart`: a test of an outage keeps
`NatsServer::start()`. `monitor_get` answers for the whole server. Raise the nextest
`docker-fixtures` group's `max-threads` only for tests that still start their own containers.

## Releases

In-tree crates (kn-core, kn-identity, kn-edge, kn-notify, `kn`) use the SDK through path
dependencies, so an SDK change reaches them in the same commit. A release is needed only for
out-of-tree modules (kn-dev spec ops/monorepo D9). Every crate under `crates/` keeps its own
`version`, all equal (0.40.0 at the move); the guest crates keep theirs (Guest crates, below).

`.github/workflows/sdk-release.yml` releases the SDK. Dispatch it on `main` twice: the first run
opens the version bump PR; after that PR merges, the second runs `cargo semver-checks`, exports and
tests the mirror tree (`scripts/monorepo/export.sh`), tags kn-dev `sdk-rust/v<version>`, pushes the
commit `mirror: kn-dev@<sha>` and tag `v<version>` to `kelta-io/kn-sdk-rust`, and tags the
`kn-conformance` and `kn-module-stub` images `:<version>`. Out-of-tree modules pin
`git = "https://github.com/kelta-io/kn-sdk-rust", tag = "vX.Y.Z"`. CI's `SDK semver` job runs
`cargo semver-checks` against the last `sdk-rust/v*` tag, so a breaking change needs a major (or,
before 1.0, minor) bump. CI's `SDK mirror` job builds and tests the export on every PR that
affects the SDK.

**The wasm guests** (kn-dev spec p4/11) are not release assets. kn-core
(`kn-core/crates/core-wasm/engine/`) and kn-sdk-web (`kn-sdk-web/packages/extension/engine/`)
commit a copy of the engine, and CI fails unless each copy is the build of
`crates/kn-js-engine/kn-js-engine.wasm.sha256`. A change that moves the engine copies it to both in
the same PR. The stubs' digests move only when `kn-extension`, a stub, the root lock file's entries
for them or the toolchain do.

NATS connection readiness: `Nats::wait_connected` checks the client's actual state on events
and a bounded timer, within the caller's original deadline. In async-nats 0.51 the Connected
callback can precede the state update; an event-only waiter can lose that transition. Paused
clock tests cover that ordering, an unreachable connection's deadline and a closed channel.


NATS test endpoints use IANA dynamic/private host ports (49152–65535), outside Kubernetes'
default NodePort range. Readiness requires JetStream health and a real client-port INFO
greeting whose server ID matches the monitor's /varz. Monitor health alone cannot prove
that node gateway traffic reaches the client endpoint. The existing 30 s readiness and
caller connection deadlines remain unchanged; container restart keeps its chosen ports.


## Phase 2 API-prefix contract

`kn_routes::ApiPrefixes::contract()` parses kn-protocol's ownership list once.
Map values are package owner names, including future services not represented by the current
`Service` enum. Both edge and migrate must validate against this same list; Core's reserved
collection names use its keys. `crates/kn-routes/public-api` is a link to kn-protocol's
`public-api/` (kn-dev spec ops/monorepo D6), so the YAML is the contract itself. Parsing rejects malformed version,
fields, names, duplicate/unsorted segments and empty descriptions.

The source workspace version is 0.16.0 because the public map's value type changed from
`Service` to `String`. An out-of-tree consumer pins one mirror tag for all SDK crates.

`HttpLayers::set_timeout(Live<Duration>)` reads the timeout on every request. Build the live
value from `Settings::live_platform()` when configuring the source itself: that view holds a
weak settings reference, so there is no settings/source ownership cycle. Before load and after
drop, it reads the compiled fallback. Deadline-aware shutdown uses
`ShutdownStep::with_deadline`: each step gets the process's one absolute deadline, including
time already spent draining intake and previous steps. Old `ShutdownStep::new` callers keep
their existing behavior.

## P2/14 authenticated tenant policy bindings

`kn-routes` mirrors kn-protocol PR #56's strict route schema. User `tenant`/`profile`
attributes are optional for platform compatibility; tenant policy sets explicitly require
both, bind the expected tenant identity and compare the profile tenant. Profile permissions
come from the current usable tenant snapshot, never the cached principal permission names.
The edge applies platform and tenant sets together and supplies current grants to both.
This schema delivery does not enable the tenant runtime compiler or claim acceptance success.

P2/14's `ConfigSubscription::with_invalidation` / `Broadcast::with_invalidation` hooks close
security admission synchronously on an observed NATS disconnect, consumer gap/stream failure,
or failed handler before retry/reload. The callback only invalidates; authoritative lifecycle
handlers alone restore state. Nats weakly holds callbacks, so dropping the owning follower
removes its hook. Callbacks must remain short and never perform remote I/O.

Source version 0.18.0 adds the closed `ColumnType::TextArray` variant for p2/15. This
extends an exhaustively matchable enum; an out-of-tree consumer pins one mirror tag for all
crates.

## P2/17 prepared security transactions

`kn-db::Db::connect_with_security_preparation` returns the ordinary Db and a dedicated
`SecurityPreparationAuthority` over that same pool. Only bootstrap wiring and Core's private
semantic write coordinator receive the authority/preparing owner; ordinary hooks/modules do
not. Preparation is fresh READ COMMITTED, locks its declared sorted metadata footprint before
Core's fixed SELECT read phase and consumes into one immutable target TenantTx. SDK verifies
role/scope/guard mechanics; Core's completed owner proves its business checks ran. Never
convert arbitrary PlatformTx, expose a generic completion boolean or promote Actor::User.
The narrowed transaction preserves TxId/backend/locks/deadline and permanently refuses DDL
(`narrow_for_apply`, below, is the one exception).
Metadata guards use reserved two-int class `0x6b6e736d`; shared→exclusive upgrades, late ordering,
foreign tenant proofs and collision upgrades fail closed. Deadlines include every executor
await; canceled/incomplete operations stay poisoned and cannot commit. Tests exercise actual
PostgreSQL/PgBouncer pool1, RLS, cached statements, role reset, cancellation and clean borrowers.
This is not a SQL sandbox against malicious trusted service code. P2/20 uses the distinct
read-only snapshot owner below; never substitute this writable RC preparation for it.


NATS fixtures share one owned, labelled bridge per Docker daemon rather than allocating a
subnet for every test process. Each server still owns its container, JetStream storage,
random private host ports and verified client/monitor server identity. Drop removes only that
container; the bounded shared bridge stays for concurrent or later users. Creation races
reinspect and validate ownership/driver/gateway, never delete or alter a foreign same-name
network. Real fixture tests cover concurrent starts, independent streams, restart, drop and
replacement without disrupting a sibling. Readiness and connection deadlines are unchanged.

Docker-backed NATS/outbox integration fixtures share nextest's two-slot docker-fixtures group
so container/JetStream startup is bounded without changing request/readiness deadlines or
skipping tests. The CPU-only suite and existing fully isolated timing/crash policies remain.

`Db::begin_platform_read(label)` installs labelled READ COMMITTED READ ONLY in BEGIN before
setup SELECTs, on the existing pool/live timeout provider. Use it for P2/17 admission, subject,
policy and receipt observations. `begin_platform` retains its existing writable behavior. This
administrative observation helper grants no new privilege and is neither20's proposed RO-RR
snapshot nor29's purpose-scoped UI preparation.

## P2/31 apply transaction

`SecurityPreparationAuthority::begin_apply(target, lock_budget, deadline)` is READ COMMITTED READ
WRITE and locks in the universal order: catalog guard `SHARE`, tenant guard `ACCESS EXCLUSIVE`, UI
input shared, the target's metadata exclusive. `preparing.conn()` then takes Core's administrator
lock. `lock_budget` caps each lock wait apart from the deadline; a lock not granted in time is
`DbError::LockTimeout` (`503 SCHEMA_BUSY`). A statement limit below the budget is raised for those
waits (`lock_statement_limit`), so a busy lock never surfaces as `StatementTimeout`.
`ExportSnapshotAuthority::begin_budgeted` gives a plan the same budget.

`narrow_for_apply` is `narrow` that keeps `TenantTx::ddl`, accepted only for this program, and
plain `narrow` refuses this program: a closed purpose, no new role. `ExportGuardMode::Share` is for
the catalog guard only: a tenant guard refuses it, and it fences no export, so it neither proves
a catalog write (`has_export_catalog_guard` is false) nor admits a new tenant.

A `DdlSession` on a transaction with a deadline runs every statement inside it, caps
`lock_timeout` by what it leaves, and `finish` restores the `lock_timeout` it found; without a
deadline nothing changes. `lock_public_targets(timeout)` takes the one platform lock
(`PUBLIC_DDL_LOCK_CLASS`, "kndp") before DDL on a shared `public` target and keeps `timeout` for
later `apply` calls until `finish`. kn-db cannot know a target, so the caller decides.

## P2/20 snapshot prerequisite

The dedicated `ExportSnapshotAuthority` is obtained only by explicit same-pool bootstrap
splitting of `SecurityPreparationAuthority`; keep it inside Core's private export owner.
Unlike ordinary paging RO-RR, it takes fixed catalog and target utility SHARE locks before
ANY SELECT (including setup). Narrowing preserves the exact target/backend/TxId and RR/RO,
restores verified application role and makes no-DDL permanent. Core must prove current
subject/field authority, bundle, owned guard identities, package/schema coherence and bounds.
Writer `export_write_guard(s)` / `begin_with_export_guards` predeclare strongest modes before
metadata; destructive lifecycle never upgrades late. `TenantTx::export_write_guard_within(mode,
timeout)` bounds the tenant guard's wait like `lock_row_within` bounds a row's: `LockTimeout`
after `timeout` (capped by the deadline), the found `lock_timeout` restored once granted (kn-dev
spec p4/03 C23: a module's enable and disable). Core/Identity writer migration and all
native/deployed P2/20 proofs are separate prerequisites; this is not a complete export feature.

## P4/06 module routes

Source version 0.30.0 (kn-dev spec p4/06): `kn_routes::Handler` gains `ModuleRoutes` and
`kn_jose::call::CallClaims`/`CallSubject` gain `route`, so exhaustive matches and struct literals
in consumers change with the pin. The derived routes of a module's `module-routes.json` always
target `kn-core`: core makes the signed module call through `kn-egress`, whose streaming send and
upgrade carry SSE and WebSocket routes, and the edge never resolves or connects to a module.
kn-service's assertion verifier is unchanged: it already accepts `cexp`/`cjti` whenever `amr` is
`oidc`, which the edge now also signs on `sse` routes.

## P4/05 module events

Module record and catalog deliveries decode the platform’s typed `evt_`, `usr_` and `org_` IDs into the SDK’s existing UUID fields (spec p10/09 R35). The decoder checks the exact prefix in each position and also accepts UUIDs from earlier signed deliveries and conformance fixtures. `EventRecord.id` retains the collection’s record wire ID for `PlatformClient` reads and writes.

Source version 0.31.0 (kn-dev spec p4/05 C9, C10, C13, C18): `kn_nats::work` gains
`OwnedSubscription` and `Work::owned` (a consumer group named at run time: one durable per module
install), `WorkSettings::max_ack_pending` (the broker's in-flight cap, shared by every process of
the group), `WorkFailure::Retry { error, after }` (a handler-chosen redelivery delay) and
`Backoff` (a delay list: `delay(n)` after failed attempt `n`, `max_deliver()` = length + 1), and
the free functions `work::delete` (a durable) and `work::durables` (a stream's durables by name
prefix). `DeadLetter::consumer` is a `String`, so a consumer binding it in SQL takes `&letter.consumer`.
`kn_nats::streams` gains `KN_MODULE_DELIVERIES`, its WorkQueue declaration `streams::deliveries`
(`config`, `provision`, `check`) and `purge_subject`. `kn-audit` vendors kn-protocol's catalog
with `tenant-module.dead-letter-replayed` and `.dead-letter-discarded` (66 audit entries). New
fields and a new enum variant change public types, so the workspace version is 0.31.0.

## P4/07 ports and native modules

Source version 0.32.0 (kn-dev spec p4/07 C7, C9, C15, C18): `kn_jose::call::CallClaims`'s
`tenant_id` and `tenant_slug` become `Option<String>` and it gains `scope`, so a consumer reading
or building the claims changes with the pin (`CallSubject` is unchanged: `CallClaims::bind` still
fills both tenant claims). A native module's base is `kn-native://<module id>`
(`call::native_base`), never an `https` URL, so the two kinds of assertion never cross (M6);
`CallVerifier::new` takes it as the audience, and `verify::Check` gains `M13` (the claims' part,
after M14). `kn_jose::system_call` is new: kn-identity builds a `Kn-System-Call` with its ring's
RSA key, and core verifies it before it parses the body. The vendored `module-call-vectors.json`
and `system-call-vectors.json` are kn-protocol 9083502's. A changed field type and a new enum
variant change public types, so the workspace version is 0.32.0.

## Guest crates (kn-dev spec p4/11)

`crates/kn-extension`, its stubs and `crates/kn-js-engine` are **guests of kn-core's wasm
sandbox**: they compile to WebAssembly and run inside it, never in a host process. Source
version 0.34.0 adds them; no other crate changes.

- **Layout.** `kn-extension` and its two stubs are members of the root workspace, so the `sdk`
  shard builds, lints and tests them for the build machine. There, wit-bindgen's imports are stubs (a
  host function panics) and `export!` only checks the type, so an extension's own logic is
  unit-tested without a host. The stubs are built as guests with the root profile `wasm-guest`
  (`panic = "abort"`, LTO, one codegen unit). They are members, not workspaces of their own,
  because cargo hashes the absolute path of a path dependency outside the workspace into every
  symbol: the stub's digest would differ per checkout. The engine **is** a workspace of its own
  (the root `Cargo.toml` → `exclude`), with its own `Cargo.lock` and release profile: it depends
  on no crate of the workspace, and its `host/` links wasmtime.
- **The lint rule.** The workspace's `unsafe_code = "forbid"` binds every host crate. A guest
  cannot keep it: wit-bindgen's output is `unsafe` (the canonical ABI's raw pointers and exported
  `extern "C"` functions). So a guest crate sets its own `[lints]` with `unsafe_code = "deny"` and
  allows it only where it must, each with a reason: on the generated `bindings` module, on the
  `export!` call (its expansion is the world's exported functions), and in the engine on the
  pre-initialization export and on QuickJS's bytecode load. Everything else of the workspace's
  lint list is repeated as it is. The sandbox contains a guest's memory safety: a guest can
  corrupt only its own instance, which lives for one call.
- **`kn-extension` and the stubs have their own versions** (`0.1.0`, `0.0.0`), not the
  workspace's. A component's digest covers the version of every crate in it (it is part of the
  symbol names), so a guest SDK that moved with every release would move every module's digest
  with it. Bump `kn-extension` (semver) only when the crate changes.
- **Build and test** (from the kn-dev root). `kn-sdk-rust/scripts/build-wasm-guests.sh
  [stubs|engine|all]` builds into `target/wasm-guests/`, reproducibly: the pinned toolchain,
  `--locked`, remapped paths, wasi-sdk by digest. `kn-sdk-rust/scripts/build-wasm-guests.sh clippy`
  lints the guest workspaces, and `cargo test --release --locked --manifest-path
  kn-sdk-rust/crates/kn-js-engine/Cargo.toml -p kn-js-engine-host` runs the built engine and stubs
  in wasmtime (`KN_WASM_GUESTS` names another directory). The shards do not run these; the root
  `ci.yml`'s `Wasm guests` job does, on every PR that touches a guest, a stub, the engine's vendored
  copy, a root manifest or lock file, the toolchain or `deny.toml`: two builds in two directories
  with one digest, the engine's equal to the committed one, then clippy, the tests, and `cargo deny`
  on the engine's workspace.
- **The engine's digest is committed** (`crates/kn-js-engine/kn-js-engine.wasm.sha256`). A change
  that moves it (the engine's source, its lock file, the toolchain, wasi-sdk, the WIT) commits the
  new one in the same PR, or CI fails. `crates/kn-js-engine/BUILD.md` lists the inputs and what
  the platform sees when a bundle runs out of fuel, stack or memory.
- **The stubs' behaviors are a contract** with kn-dev's black-box cases and kn-core's tests
  (`crates/kn-extension/README.md` → The conformance stubs). Change one only with the spec.

## Module SDK (kn-dev spec p4/10)

Source version 0.35.0 adds `crates/kn-module`, `crates/kn-conformance` and `crates/kn-module-stub`;
no other crate's public API changes (0.33.0's async, bounded kn-jose replay guard is what
`kn-module` verifies with).

- **Contracts.** `crates/kn-module/protocol/` and `crates/kn-conformance/protocol/` hold links to
  kn-protocol's directories and files (kn-dev spec ops/monorepo D6; `monorepo/symlinks.txt`); the SDK
  mirror export dereferences them. The typify
  types in `kn-module/src/protocol/generated.rs` are checked in; a test regenerates and compares.
- **Images.** The root `ci.yml`'s `Images` job builds each Dockerfile with the kn-dev root as its
  context and, on a push to `main`, pushes `ghcr.io/kelta-io/kn-conformance` and
  `ghcr.io/kelta-io/kn-module-stub` as `:<commit>`; the SDK release adds `:<version>`. Locally,
  from the kn-dev root: `docker build -f kn-sdk-rust/crates/kn-conformance/Dockerfile .`.
- **The kit's own test.** `kn_conformance::tests::stub_passes_every_check` runs every check
  against the stub in process; `each_check_fails_against_a_module_that_breaks_it` breaks one
  property per case. A change to the stub, a check or the protocol runs both.

## P4/14 isolated module UI (retired by p4/16)

Source version 0.36.0 added `kn_routes::Base::IsolatedUi` for core's `core.ui.isolated`; kn-dev
spec p4/16 C14 removed it again (next section).

## P4/12 redirect answers, `route.ui`, `route.settings`, `stripe-v1`

Source version 0.37.0 (kn-dev spec p4/12; kn-protocol `d859775`). Struct literals of
`kn_routes::module::ModuleRoute`, `kn_jose::call::RouteClaim` and `kn_conformance::fixtures::Sign`
in consumers change with the pin.

- **`kn_routes::module`** (C19): a route may declare `answer: {kind: "redirect", hosts}`.
  `ModuleRoute.answer` is `Option<Answer>` (`Answer::Redirect { hosts }`, `Answer::hosts()`).
  `check` refuses it (`notAllowed` at `/routes/<n>/answer`) on a `public` route, on an `sse` or
  `ws` route, and when `methods` are not exactly `[POST]`; a host is `is_answer_host`: a lower-case
  DNS name of two or more labels, no port, wildcard or address literal, 1 to 8 of them, unique.
  `compile` is unchanged: the derived edge route never carries `answer`, and core reads it from
  the installed version's file (`kn_routes::module::tests::redirect_answer_rules`, the vendored
  `answer-*` vectors in `schema_vectors`).
- **`kn_jose::call::RouteClaim`** gains two optional members core signs on a route call: `ui`
  (C33: the tenant's shell base, `{platform.ui-base-url, else platform.public-base-url}/{slug}`)
  and `settings` (the install's resolved settings, when the version declares any). A route call's
  body is its caller's, so both travel in the claim. The verifier accepts a claim with or without
  them (vector `route-required-with-ui-base`).
- **`kn-module`**: `RouteCall::ui()`, `RouteCall::settings()` and `settings_as::<S>()` (the claim's
  settings, `{}` without the member; never the body's). The `testing` stand-in: a route call
  carries `ui` (`{api base}/{slug}`; `CallOptions.route_ui`, `omit_route_ui`) and
  `CallOptions.settings` as `route.settings`; the record API's `filter[field]` and
  `filter[field][op]` also match a to-one relationship's id (`op` one of `eq`, `neq`, `in`,
  `isnull`, `gt`, `gte`, `lt`, `lte`, added for kn-dev spec p6/02's fan-out; any other operator is
  `400 INVALID_QUERY`), an update merges `relationships`, and `TestPlatform::set_unique(collection,
  field)` makes a second holder `409 UNIQUE_VIOLATION`.
- **`kn-conformance`**: the fixture scheme `stripe-v1` (C26: `t=<now>,v1=<hex HMAC-SHA256 of
  "<t>.<body>">`, `fixtures::tests::stripe_v1_signs_as_stripe`) and the check `route.ui-claim` (a
  module serves a route call whose claim carries `ui`; a strict claim parser answers `401` and
  fails it). Route calls carry the fixtures' `settings` in the claim.


## P5/01 delegated tokens

kn-dev spec p5/01 (a module route that acts for its caller). Exhaustive matches and struct
literals of the types below change in consumers.

- **`kn-service::assertion`**: `Amr::Delegated` (kn-identity's `auth_method` `delegated`); every
  PAT rule binds it too (`amr != Some(Amr::Oidc)`). `Assertion::actor` is the install's service
  principal (`act.sub`), present exactly when `amr` is `delegated` (C14). `Credential` is an enum:
  `AccessToken { expires_at, jti }` (`cexp` + `cjti`, `amr` `oidc`) and `Pat { expires_at, id }`
  (`cexp` + `cpid`, `amr` `pat`, only on an acting module route); step 14 refuses `cjti` with
  `cpid` and any other pairing (C13). Testing: `TestSigner::for_request_delegated` and
  `for_request_with_pat(…, (expires_at, id))`.
- **`kn-revocation`**: `pat_id_key(id)`, the `pid.<id>` marker core writes beside every
  `pat.<sha256>` one, in the same transaction (C15); the edge reads it only to check a delegated
  token's PAT source.
- **`kn-routes::module`**: `ModuleRoute.acts_for` (`actsFor: "caller"`), allowed only on a
  `required` `http` or `sse` route (`notAllowed` otherwise, C1); `compile` is unchanged.
- **`kn-jose::call::RouteClaim`**: `acts_for` (`ActsFor::Caller`), signed by core on an acting
  route's call, so a module tells the delegated `Kn-Access-Token` from its principal's.
- **`kn-module`**: `RouteCall::acts_for()`; the handler's `platform()` uses the delegated token on an
  acting route, and a claim that disagrees with the declaration is refused (C20).
- **`kn-conformance`**: the check `route.acts-for` (the module refuses a call whose claim's
  `actsFor` differs from its declaration).
- **`kn-audit`**: `Actor.via` (`{type: module, userId}`, C18) and the catalog entry
  `delegated-token.issued`.

## P5/01 C22–C28 the install principal's token on an acting route

kn-dev spec p5/01 C22–C28 (security paths: `kn-jose`, `kn-routes`, `kn-module`, `kn-egress`).
Struct literals and exhaustive matches of the types below change in consumers. **The next SDK
release must be a minor bump: 0.46.0 → 0.47.0** (this change does not bump the version).

- **`kn-routes::module`**: `ModuleRoute.principal` (`principal: true`), allowed only on a `required`
  `http` route with `actsFor`, without `oauthResource`, whose `permission` is not `API_ACCESS`
  (`notAllowed` at `/routes/<n>/principal` otherwise); `compile` is unchanged. Vectors `*principal*`.
- **`kn-jose`**: `CallClaims.pth` (the base64url SHA-256 of `Kn-Principal-Token`); M10 checks it
  like `ath`, refuses it without `route.actsFor` and when it equals `ath`. `grant::GrantClaims`
  gains `acting: Option<Acting>` (`caller`, `tenant_module_id`, `route`, `max_exp`) and the builder
  `GrantClaims::acting`. New vectors in `module-call-vectors.json`.
- **`kn-module`**: `CallContext.principal_token` (a `Secret`); `RouteCall::principal()` is a second
  `PlatformClient` with the acting principal token, `Some` only on a declared `principal` route
  whose call carries a verified header; the router answers `401` when `pth` and the declaration
  disagree. Testing: `CallOptions.principal_token`, the faults for a tampered or missing header.
- **`kn-conformance`**: the checks `route.principal-token`, `route.principal-token-binding` and
  `route.principal-token-undeclared` (60 checks). The stub declares one `principal` route.
- **`kn-egress`**: `BodyStream::buffered(bytes)`, a body already read whole (core reads a
  `principal` route's answer to check it for reflected tokens).
- **`kn-audit`**: the catalog entry `acting-principal-token.issued` and its typed details
  `ActingPrincipalTokenIssued` (152 entries).

## P5/14 module route request headers

kn-dev spec p5/14 C4. Struct literals of `kn_routes::module::ModuleRoute` in consumers change.

- **`kn-routes::module`**: `ModuleRoute.request_headers` (`requestHeaders`: 1 to
  `MAX_REQUEST_HEADERS` names, `is_request_header_name`, distinct case-insensitively), only on a
  `required` route (`notAllowed` at `/routes/<n>/requestHeaders` otherwise). A name
  `is_refused_request_header` is `notAllowed` at its own pointer: spec p4/06 C14's lists, which
  live here (`REQUIRED_FORWARDED`, `PUBLIC_STRIPPED`, `PUBLIC_STRIPPED_PREFIXES`) and which
  kn-core's `module_routes::headers` uses, the credential-name patterns and the framing headers.
  `compile` is unchanged: the derived edge route never carries the list.

## P5/14 installed native calls and `route.deadline`

kn-dev spec p5/14 C3, C18. Struct literals of `kn_jose::call::RouteClaim` in consumers change.

- **`kn-jose`**: `RouteClaim.deadline: Option<i64>` (absolute Unix epoch milliseconds, skipped
  when `None`); `call::is_install_id` (a canonical lower-case UUID) and
  `call::is_installed_native_call(aud, sub)`; `VerifiedCall::is_installed_native`. On a
  `kn-native://<id>` audience, `sub` is the module id (no `Kn-Access-Token`, no `ath`) or an
  install id (token, `ath` and the tenant claims required, no `scope`). M10 refuses the crossed
  cases ("installed native call without a token", "access token on a native call"); M13 refuses
  any other `sub`. Vectors: `native-installed-route-call`, `native-installed-call-without-a-token`,
  `native-module-sub-with-ath`, `native-sub-another-module`, `route-with-deadline`.
- **`kn-module`** (security path): `verify::native_kind` tells `Own`, `Platform` and `Installed`
  apart; an installed native call has no `InstallStore` lookup, the `TenantCheck` still runs and
  `platform()` carries the call's token. `RouteCall::deadline()`; a route call's timeout is the
  least of its declared one and `route.deadline` (`call::until_epoch_ms`). Config: with
  `Audience::Native`, `KN_MODULE_API_BASE` may be `http` on `localhost` or a loopback or private
  IP literal, or a single-label name (a compose or cluster service name; a dotted name is not).
  Pack: a `tier: tenant` version whose every capability is native packs without a
  `baseUrl` (`native_only`). Testing: `SignedCall::installed_native`,
  `CallOptions::{installed_native, route_deadline}`.
- **`kn-module`, kn-mcp's other needs** (C4, C8, C13): `PlatformClient::request(method, segments,
  query, body)` (one request below `/{slug}/api/`, no paging, `Value::Null` for an empty `2xx`);
  `AllowedHeaders::declared` and `declared(name)` (the route's `requestHeaders` core forwarded);
  an `sse` handler's `Err(Box<RouteAnswer>)` may be a non-`2xx` with any body or `202` with an
  empty body and `Content-Type: text/event-stream` (`routes::plain_sse_answer`). A new field of
  `AllowedHeaders` changes its struct literals in consumers.
- **`kn-conformance`**: `Version::tier`; `run --native <id>` on a `tier: tenant` manifest signs
  route calls as installed native calls and checks that one without a token is `401` (M10).

## P8/06 the issuer's address

kn-dev spec p8/06 R18 (a security rule). `kn-module`'s `PlatformClient::issuer_request(method, path,
query, body)` reaches kn-identity's JSON:API routes (`/connected-app-grants`,
`/user-delivery-work/{operationId}`), which live on the tenant's issuer, not below `/{slug}/api/`. It
replaces `request_path`, which sent them to `/{slug}/…` of the API base, where the edge serves the
shell. The request still goes only to `KN_MODULE_API_BASE`'s origin. `ModuleConfig::issuer_base`
(`IssuerBase::parse`, spec p1/09a's rules) says how the edge serves the issuer there: below the base's
path (all-in-one, `/auth/{slug}{path}`), or with the base's `Host` (split). It is `None` by default and
no `KN_MODULE_*` variable sets it: a native module sets it from its own bootstrap value (kn-mcp:
`KELTA_AUTH_ISSUER_URI`). No caller names a host. The client is HTTP/1.1 only, so the edge reads one
`Host`. No redirect is followed (C24), and a path is refused (`ClientError::Request`) before any
request when it is not absolute, has an empty, `.` or `..` segment (also percent-encoded), an encoded
`/` or `\`, a `\`, `?`, `#` or control character, or begins with `/modules/`. Tests:
`client::tests::{token_only_to_the_api_base_origin, no_dot_segments, issuer_paths_use_the_issuer_path,
issuer_host_on_its_own_origin, no_issuer_base_is_refused, unlisted_module_path_refused}`,
`config::tests::issuer_base_is_a_path_or_a_host`. Breaking for out-of-tree modules (a removed method, a
new `ModuleConfig` field): the next SDK release is a minor bump.

## P8/06 R7 delegated module reads

kn-dev spec p8/06 R7 and p8/05 C9 (security rules; Craig's decision 2026-12-08). A module route may
declare `delegatedCallers: true` (`kn-routes`: only on a non-acting `required` route whose methods
include `GET`; the derived `Route` carries it). `kn-module`'s `PlatformClient::module_get(module,
path, query)` (JSON:API) and `module_bytes(module, path, query, max_bytes)` (`ModuleBytes
{content_type, body}`, `Accept: */*`, a body past `max_bytes` refused as it streams) send a `GET`
to `/{slug}/modules/{module}{path}`. The module id must pass `kn_jose::call::is_module_id` and the
path the same segment checks as `issuer_request`; the token goes only to the API base's origin.
`Outbound.max_body` lets the transport cap a body below `MAX_ANSWER_BYTES`. Tests:
`client::tests::{module_route_needs_get, module_route_refuses_other_methods,
bytes_refuses_a_long_content_length, bytes_stops_at_the_bound, bytes_keeps_content_type}`;
`kn-routes` vectors `delegated-callers*`.

## P6/02 conditional updates

kn-dev spec p6/02 C21. First released in 0.42.0 (0.41.0 was cut before it). `kn-module`'s `ClientError` gains `Stale` (`409
STALE_WRITE`), so an exhaustive match on it in a consumer changes with the pin (kn-mcp maps it back
to an API error). `PlatformClient::update_if_match(collection, id, etag, document)` sends `If-Match`;
`kn_module::etag_of(resource)` reads `meta.etag`, else derives kn-dev spec p1/08 R29's tag from
`attributes.updatedAt` (a list resource carries no `meta.etag`); `ClientError::status()`. Tests:
`client::tests::{update_if_match_sends_the_header, stale_write_is_client_error_stale,
etag_of_reads_meta_or_derives_from_updated_at}`.

## P6/05 the shared SNS verifier

kn-dev spec p6/05 C17. A new crate, `crates/kn-sns`: kn-notify's SNS verifier (spec p5/13
C14–C18) moved out of `kn-notify/crates/kn-notify/src/feedback/` with its tests and its test-only
chain, so a tenant module (kn-support's inbound route) verifies SNS with the same code. Behaviour
is unchanged except the certificate cache: it is keyed by the URL and the policy's subject list,
and each `verify` names a fetch scope that holds at most one of the four fetch slots.
Out-of-tree modules get it from the first `sdk-rust` release after this change.

`kn-module` gains two things kn-support needs (spec p6/05 C20, C11):
`PlatformClient::read_credential_full(key, purpose)` answers a `CredentialRead` with the
credential's non-secret `properties` (a region, an endpoint, a key's `previousUntil`) beside its
`secret` (`read_credential` keeps answering the secret only; `CredentialRead`'s `Debug` shows the
properties only). `TestPlatform` now writes a fresh `meta.etag` on every create and update (and on
`put_record` when the record carries neither `meta.etag` nor `updatedAt`) and answers a `PATCH`
whose `If-Match` differs with `409 STALE_WRITE`, as the platform does. Tests:
`testing::tests::the_api_answers_the_client` (the credential read with properties, the stale
`If-Match`).

## P6/06 a direct call's record

kn-dev spec p6/06 C6. `kn-module`'s action handler now reads the call body's `record` (kn-protocol
`action-call.v1`: `{type, id}` or `null`): `Call::record()` answers a `RecordRef { collection, id }`,
the record a direct call names (core checked the caller may read it) or a record-triggered run's
record, else `None`. `CallMeta` gains `record`, so a struct literal of it in a consumer changes
with the pin (every one in this crate uses `..CallMeta::default()`). The `testing` stand-in:
`CallOptions.direct` signs a direct action call (`direct: true`, `runId`, `flowId` and `step`
`null`, `visitId` the `callId`) and `CallOptions.record` sends `record`. Test:
`actions::tests::direct_call_carries_its_record`. Out-of-tree modules get it from the first
`sdk-rust` release after this change.

## P6/08 module quotas

kn-dev spec p6/08 C16. `kn-module` gains `PlatformClient::consume_quota(key, amount)` (`POST
/{slug}/api/module-quota-consumptions`), answering `QuotaUsage` (`used`, `limit`, the period);
`QuotaRefusal::of(&error)` reads a `409 QUOTA_EXCEEDED`'s `limit` and `used` (`left()`: what a
smaller consume may still take). `pack`'s manifest check knows `quotas[]` (a keyed list) and the
constraint `QUOTAS_NEED_REGISTRY`; `kn-module-pack` leaves that source rule to the registration,
since a pack cannot know where the version goes. The `testing` stand-in answers the consume
route from `TestPlatform::set_quota(key, limit, used)` (`404` for an unknown key, `409` with
`meta` past the limit, nothing consumed) and reads it back with `quota_used`. Test:
`testing::tests::the_api_answers_the_client`. Out-of-tree modules get it from the first
`sdk-rust` release after this change.

## P4/16 no module code UI, stream answers

kn-dev spec p4/16 C14. A module's UI is catalog views (`ui-views`, `ui-routes`,
`ui-slot-assignments`, `ui-messages` in its package), never code. Exhaustive matches and struct
literals in consumers change with the pin:

- **`kn_routes::Base`** has no `IsolatedUi`: a routes file naming `isolated-ui` does not parse
  (`kn_routes::tests::no_isolated_ui_base`).
- **`kn_routes::module`**: a route may declare `responseMode: "buffered" | "stream"`
  (`ModuleRoute.response_mode`, `ResponseMode`, default `Buffered`). `stream` is allowed only on
  kind `http` with `methods` exactly `["GET"]`, else `enum` at `/routes/<n>/responseMode`.
  `compile` gives a stream route `timeouts.idleMs` = the stream idle maximum, which kn-edge uses
  as the per-read timeout (`module::tests::response_mode_stream_only_on_an_http_get`, the
  vendored `stream-*` and `response-mode-unknown` vectors).
- **`kn_module::routes::RouteAnswer::stream(status, content_type, content_length, body)`**: a
  body of `Stream<Item = Result<Bytes, io::Error>>`, sent with `Body::from_stream` and
  `Content-Length`. `.header(name, value)` works on every answer (`Content-Disposition` included).
  The same type and encoding checks apply; a body that runs over or ends short of its length
  aborts the response with an error, never a clean short end
  (`routes::tests::stream_answer_sends_its_length`, `stream_answer_aborts_on_a_wrong_length`).
  Core's errors for a stream route are `502 MODULE_RESPONSE_INVALID` with reason `TOO_LARGE`
  (`meta.limit`) or `CONTENT_LENGTH`.
- **`kn_module::pack`** refuses a manifest `ui` member or a `ui/` directory:
  `INVALID_MANIFEST`, constraint `uiCodeRetired` (`UI_CODE_RETIRED`), pointer `/ui`, detail
  `UI_CODE_RETIRED_DETAIL` (`pack::tests::refuses_ui`). `Packed::ui_files`, `Code::Ui` and the
  `/ui/**` serving are gone.
- **`kn-conformance`**: `version.ui` is replaced by `version.no-ui`, failed while the manifest
  has `ui` (`version::tests::no_ui_reports_the_member`). The vendored `module-surface.json` and
  `ui-bundle-manifest.v1.schema.json` symlinks are deleted.

Out-of-tree modules get it from the first `sdk-rust` release after this change.

## P9/02 assignment bindings

kn-dev spec p9/02 R18, R25 (security paths). Struct literals of the types below change in
consumers.

- **`kn-service::assertion`**: `Assertion::binding` (`Option<Binding>`: `node` and `assignment`,
  the assertion's `nid` and `aid`; `Binding::is_root(tenant)` is `node == tenant`). A user
  assertion (`sub`) carries both or is refused (`Malformed`: "sub needs nid and aid"); one
  without `sub` carries neither ("nid and aid need sub"); each must be a UUID. kn-protocol
  `kn-assertion.v1`'s `dependentRequired` says the same. Testing: every `TestSigner::for_*` signs
  a binding for its subject, `TestSigner::bound(binding)` names it, else
  `testing::default_binding(tenant, subject)` (the root node, a stable fake assignment id);
  `sign_claims` adds nothing. Tests: `assertion::tests::{a_valid_assertion_is_accepted,
  sub_without_nid_or_aid_is_refused, the_test_signer_binds_every_subject}`.
- **`kn-jose::grant`**: `DelegationClaims.org_assignment` and `DelegationRequest.org_assignment`
  (kn-protocol `delegation-grant.v1` `claims.org_assignment`): the source credential's
  assignment, which kn-identity mints only when it equals the source's own binding.

## P9/04 the tree table

kn-dev spec p9/04 R9, R10 (a security path: `crates/kn-routes/`). `kn_routes::tree` parses
kn-protocol's `generated/tree-operations.json` (every operation's `x-kn-tree` tag), read through the
crate's link `crates/kn-routes/tree-operations.json` (monorepo/symlinks.txt; the mirror export
dereferences it). `TreeTable::parse` refuses an unknown member or scope and two entries of one
owner and method that match the same path equally (a tie); `Entry` and `Tag` are `deny_unknown_fields`.
`scope_of(owner, base, method, rest)` is the one question the edge and core ask: the most specific
tenant entry (at the first segment where two differ, a literal beats a parameter), `HEAD` takes its
`GET`'s entry unless the table has its own, `OPTIONS` none, and a `{name}` segment never matches a
segment that starts with `_`. `Scope::admits_non_root` is true for `reach`, `self` (`Scope::Own`)
and `subtree-admin`. `entry_of_shape(owner, method, template)` is the exact-shape lookup of kn-core's
route test, never a request. New public items only, so no version bump. Tests: `tree::tests`.

## P9/03 node bindings

kn-dev spec p9/03 (security paths: `kn-db`, `kn-jose`). Calls and struct literals of the types
below change in consumers.

- **`kn-db`**: `begin_tenant`, `begin_tenant_read` and every `narrow` take a
  `NodeBinding` (R1, R2): `NodeBinding::node(id)` for a verified caller's node,
  `NodeBinding::root(label)` for a path with no verified caller (each call site listed in its
  service's `scans::root_bindings`, R38). The `BEGIN` message sets `app.current_org_node` beside
  the tenant (still one message, `begin_is_one_message`); a root binding adds `SET LOCAL ROLE
  kn_org_root` (R3), picked from the ids alone, and every role switch back (`TenantTx::ddl`'s
  `finish`, `narrow`, `narrow_for_apply`, `reset_to_tenant`, the export's narrow) restores the
  bound role (R4). `TenantTx::node()`, `is_root()`, `node_predicate()` (`NodePredicate`: the
  explicit reach for sea-query, `None` at the root, R21). `policy` holds the reach texts
  (`tree_policies(TreeScope)`, `reach_expression` (E2), `point_probe` (E1), `root_check`,
  `TREE_POLICY_NAMES`, `ROOT_ROLE`, `ORG_NODE_COLUMN`); `DdlOp` gains `AddOrgNodeColumn`,
  `ReplaceTreePolicies` and the unique key's `scope` (R11, R15, R31). `migrate`'s role contract
  refuses a missing or misshapen `kn_org_root`, unequal grants and a data policy `TO` another role
  (R5, R6, R12a), and mirrors the app role's grants onto it (`mirror_app_grants`).
  `testing::check_catalog`'s convention 8 (`Convention::TreeScoped`): a tree-scoped table has the
  column, its index and exactly one policy set. The trybuild fixture
  `tests/ui/fail/tenant_tx_without_node.rs` keeps a `TenantTx` from being made without a node.
- **`analytics` (kn-dev spec p10/17).** Beside `kn_org_root` the cluster provisions `kn_analytics_reader` (`NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB NOREPLICATION`, `default_transaction_read_only = on`, statement, idle and lock timeouts): the one role a replication login holds. `analytics_role_problems` and `published_schema_problems` check the role, its members (recursive, so a superuser's implicit membership never counts) and the catalog; `kn migrate` logs `ANALYTICS_ROLE_UNSAFE` and does not stop. `DdlOp::Analytics(AnalyticsOp)` renders the published schema `an_<slug>__<name>_v<N>[__n<8hex>]` and its views (security-definer-free, tenant literal baked in, owner `kn_platform`, ALL revoked from PUBLIC, the app role and `kn_org_root`), and the `_meta`/`_columns`/`_schema_changes` views; `check_filter` refuses any row filter text that is not a closed predicate. Tests: `kn_db::analytics::tests`, `kn_db::tests::analytics`. `Db::build_analytics_cursor_index` builds a cursor index with `CREATE INDEX CONCURRENTLY` on a detached connection under `kn_platform` (the `core.analytics.index` job, R20), and `platform_catalog_check` runs the R38 catalog check for the health job.
- **`kn-jose::call::Caller`** gains `org_node` and `org_assignment` (R39): core signs the user's
  binding on a route call to a native module (`kn-native://`), and `CallClaims::bind` drops both
  on any other audience, so an `http` module's claims are unchanged. A native module forwards the
  assertion to core's `POST /internal/modules/record-access`, which answers within that reach.
- **`kn-outbox`**, **`kn-jobs`**, **`kn-audit`**: their tenant transactions bind the root with a
  label; `kn_outbox::testing::catalog_exceptions` adds the queue tables' `TreeScoped` exceptions,
  and `kn_jobs::testing::catalog_exceptions` (new) gives `job_queue`'s and `job_queue_dead`'s.

Breaking for out-of-tree modules: the next SDK release is a minor bump.

## P9/06 module node context

kn-dev spec p9/06 R43–R48, R62 (security paths: `kn-jose`, `kn-routes`, `kn-module`, `kn-service`'s
`assertion.rs`, `kn-telemetry`'s `tenant`). Struct literals and calls of the types below change in
consumers.

- **`kn-jose::call::Caller`**: `org_node` and `org_assignment` are renamed `nid` and `aid`
  (kn-protocol `module-call-assertion.v1`: both or neither, `dependentRequired`), and core signs
  them on **every** route call, an `http` module's too: `on_native` is gone. `Caller::node()` and
  `assignment()` parse them; `Caller::bound(Option<(Uuid, Uuid)>)` sets both. Vector
  `route-required-with-binding`.
- **`kn-routes`**: `Route.tree` and `ModuleRoute.tree` (`tree: reach | self | root-only`, kn-protocol
  `module-routes.v1`, vectors `tree*`; core's package check adds `treeReachNotEnforced` for `reach`
  on an out-of-tree module and `treeNeedsActsFor` for `self` without `actsFor`); `compile` carries
  it to the derived edge route. `tree::MODULE_OWNER_PREFIX`,
  `TreeTable::has_owner`, and `TreeTable::route_scope(owner, base, method, rest, route_tree)`: the
  table's entry when the owner has one, else the route's own `tree` (only `self` admits a non-root
  binding for a module the table does not know), else `root-only`. The edge and core ask the same.
- **`kn-module`**: `RouteCall::caller().node()`; `RecordEvent.org_node_id` and
  `CatalogEvent.org_node_id` (`#[serde(default)]`); `client::Event::org_node(Option<Uuid>)` sends
  `relationships.orgNode` on `POST /{slug}/api/module-events` (absent: the tenant's root); a route
  call's `module.call` span carries the caller's node.
- **`kn-telemetry::tenant`**: `NODE_ATTRIBUTE` (`kn.org_node.id`, a reserved name, a CI guard like
  `kn.tenant.id`) and `record_node(&Span, tenant, node)`: exported on spans beside the tenant
  only, never alone. Log records and stdout lines do not carry it yet.
- **`kn-service`**: the request span records the assertion's node with its tenant.

Breaking for out-of-tree modules (the `Caller` rename, `on_native`, new struct fields): the next SDK
release is a minor bump, and kn-billing moves with it.

## P9/06 audit node

kn-dev spec p9/06 R56 (security paths: `kn-db`). Calls and struct literals of the types below
change in consumers.

- **`kn-db`**: `NodeBinding::assigned(node, assignment)` binds a verified user's node with the
  assignment it came through (the assertion's `nid` and `aid`), or a hop of work with the
  assignment it acts through; `NodeBinding::node(id)` keeps no assignment, and
  `NodeBinding::assignment()` reads it back. `TenantTx::assignment()` is the transaction's
  assignment (`None` at a root binding made by `root(label)` and for `node(id)`). Below the root
  the `BEGIN` message also sets `app.current_org_assignment` (`policy::ASSIGNMENT_SETTING`), which
  `org_assignment`'s read policy reads (`id = <assignment>`, `bound_user_tree_policies`), so a hop
  at a node reads the assignment it acts through when that sits above the node (R3's check, R11's
  writer binding). kn-jobs' `NodeContext::binding()` and the worker's first transaction (the claim now
  returns `ClaimedJob::assignment`) bind it.
- **`kn-audit`**: `Actor.org_node` and `Actor.org_assignment` (`orgNode`, `orgAssignment` in
  kn-protocol `audit-event.v1`). `enqueue` places an actor the producer left unplaced: a user takes
  the transaction's `node()` and `assignment()`, every other actor the tenant's root with no
  assignment; `enqueue_for` (no transaction) places the root. A producer that knows the caller's
  binding outside a transaction bound to it sets it with `Actor::at(node, assignment)` (kn-files'
  route calls, from the signed `caller.nid`). `check_received` refuses a platform event that
  names either, and an assignment on any actor but a user. Core's writer stores them as
  `audit_event.actor_org_node_id` (not null, the root for events from before) and
  `actor_org_assignment_id`. The catalog gains `records.ancestor-read` (details
  `RecordsAncestorRead`) and `work.org-context-ended` (`WorkOrgContextEnded`). Test:
  `tests::actor_carries_the_node`.

## P9/06 work node context

kn-dev spec p9/06 R1–R8 (security path: `kn-jobs`). Calls of the types below change in consumers.

- **`kn-jobs`**: `job_queue` and `job_queue_dead` gain `org_node_id`, `org_assignment_id` and
  `bound_at` (named checks `job_queue_context_check`, `job_queue_dead_context_check`: no
  assignment only at the root); the dead move copies them and a replay restores them with
  `bound_at` = now. `JobQueue::enqueue(tx, &NodeContext, job)` is the only enqueue. A
  `NodeContext` is made only by `NodeContext::bound(tx, assignment, actor, &dyn ContextCheck)`
  (the transaction's node, checked, stamped with the database clock), `narrowed(tx, node,
  assignment, bound_at)` (a node in the transaction's reach, by the E1 probe; else
  `ContextError::OutOfReach`) or `system(tenant, label)` (the root, no assignment;
  `scans::context_has_three_constructors`). The worker binds every tenant transaction of a job
  at its node (`Job::context()`, `Job::binding()`), and before the handler runs the builder's
  `context_check` (`WorkersBuilder::context_check`, kn-core's `core_org_tree::hop::HopCheck`): an
  ended context calls `give_up(…, GiveUp::ContextEnded(EndReason))` and moves the job to dead with
  reason `org-context-ended: <reason>`. `JobError::ContextEnded`. Tests: `it::context::*`.

Breaking for out-of-tree modules (`enqueue`'s signature, `GiveUp`'s new variant): the next SDK
release is a minor bump.

## P9/07 the bound user

kn-dev spec p9/07 R14 (a security path: `kn-db`). `NodeBinding::node_of_user(node, user)` binds a
verified caller's node and names its user: below the root, the `BEGIN` message also sets
`app.current_user_id` (`policy::USER_SETTING`), which `org_assignment`'s policies read so a caller
sees its own assignments at every node (`policy::bound_user_tree_policies`); the same read branch takes a row whose `service_principal` (`policy::SHARED_ROW_COLUMN`) is true, a service principal's root assignment, which a capability's principal reads in a node-bound write. At the root the user is
never set (`begin_is_one_message`). `NodeBinding::node` is unchanged. `NodeBinding::with_user(user)`
adds the user to a binding that already names its assignment (p9/06's `assigned`): core binds a
verified caller below the root with both, at the root with the assignment only. `kn-audit`'s catalog gains
`org-node-invitation.sent` and its typed details `OrgNodeInvitationSent`. New public items only.

## P9/11 node meters

kn-dev spec p9/11 R9, R10, R34 (a security path: `kn-db`'s `ddl.rs`). `DdlOp` gains `AddNodeMeter`,
`DropNodeMeter`, `RebuildNodeMeter` and `RebuildSeatMeters`, and the crate exports `Meter` and `NODE_METER_TRIGGERS`. The
trigger function and the counter tables are kn-core's (migration `0150_node_quotas.sql`): kn-db
renders only the triggers that call it and the rebuild over the counters. New enum variants change
an exhaustive match on `DdlOp` in a consumer: the next SDK release is a minor bump. Tests:
`ddl::tests::{node_meter_renders_no_value, node_meter_rebuild_names_the_tenant_and_the_quota,
seat_meter_rebuild_names_the_tenant}`.

## P9/10 custom hosts

kn-dev spec p9/10 R21 (a security path: `crates/kn-routes/`). `Route` and `DeclaredRoute` gain
`custom_hosts: Option<CustomHosts>` (`customHosts`), so their struct literals in consumers change;
`Route::custom_hosts()` gives the default (`tenant` on a `tenant: true` `root` route, else `none`).
`validate` refuses `tenant` off a tenant `root` route, `shared` off a tenantless `root` route,
`refresh` off a tenant `issuer` route, a `shared` or `refresh` path whose first segment is not a
literal, two groups claiming one first segment, and the handler `custom-host` (`Handler::CustomHost`)
anywhere but one tenantless public `GET`/`HEAD` `root` route with `customHosts` `shared`.
`custom_host_reserved_segments(routes)` gives the `shared` and `refresh` first literals. Test:
`kn_routes::tests::custom_host_attribute_validates_literal_first_segments`. A new field and enum
variant change public types: the next SDK release is a minor bump.

## P9/09 customer-brought identity

kn-dev spec p9/09 R24, R32. `kn-settings`: `Definition` gains `combine: Option<Combine>` (a new
field: struct literals in consumers change), `Combine` (`intersect`, `union`, `any`, `max`,
`min-nonzero`; `as_str`, `fold`); a tenant snapshot folds a combined definition's node values
along a node's path with its base value, so `View::with_nodes(path)` answers the combined value and
names the nearest contributing node; a definition without `combine` keeps p9/08's nearest value.
`kn-audit`'s catalog gains `org-node-email-domain.{added, verified, lapsed, expired, moved,
removed}` and their typed details, and `federated-user.provisioned` / `.remapped` gain
`orgNode` and `assignment`. A new field changes public types: the next SDK release is a minor bump.

## P10/02 atomic writes

kn-dev spec p10/02 R26. `kn-module` gains `PlatformClient::transaction(&[Value])`
(`POST /{slug}/api/operations`, `ATOMIC_MEDIA`'s `ext="https://jsonapi.org/ext/atomic"` as `Content-Type`
and `Accept`): the operations of the JSON:API Atomic Operations extension in one transaction, the
call's `Idempotency-Key` as the request's, so a retried call replays the stored answer. It answers each
`atomic:results` entry in order; a refusal is `ClientError::Api` with every error object, and
`AtomicRefusal::of(&error)` maps them to their operation index, in-operation pointer and `lid`. The
`kn-jsonapi` negotiation needs no change (`Policy::ext` is per route already). Test:
`kn_module::client::tests::transaction_helper_sets_the_key_from_the_call_id`.

### Web Push egress preflight (kn-dev P6.14)

`kn-egress::Egress::validate_destination` checks the same URL and DNS/address policy as each send
without connecting, bounded by the supplied timeout. A later send always resolves again and pins
only its own checked addresses. `Request::private_path` redacts capability URL paths in Debug
(the query was already omitted). The TLS/no-redirect guard is unchanged. `Egress::send_head` uses that same guard and deadlines,
drops the provider body without polling it, and returns status/headers with a redacted Debug.
The local TLS fixture
`preflight_does_not_connect_and_send_pins_a_fresh_guarded_lookup` exercises this boundary.

The earlier buffered, streamed and upgraded rebinding fixtures accept `Unreachable` or
`Timeout` when the second lookup returns an unused loopback address. On macOS that address can
time out instead of refusing the connection immediately; all three parent-build tests reproduced
the distinction. Each test still asserts exactly two lookups across two calls and exactly one
accepted fixture connection. Runtime error classification is unchanged.

## P8/37 MCP fast path

kn-dev spec p8/37 R9, R11a, R19d. `kn-nats`: `BroadcastSubscription::with_discarded` and
`ConfigSubscription::with_discarded` call a payload-free hook for every event the follower throws away
unread (the tenant check refuses it, its payload cannot be read, or its type, tenant or collection does
not match its subject), before the next event is handled; a follower that sets none is unchanged.
`kn-module`: `PlatformClient::authority_digest()` (the SHA-256 of the call's token, never the token),
`PlatformClient::request_answer_within(…, max_bytes)`, and `RouteCall::try_admit(per_caller)` beside
`admit`, on `InFlight::try_acquire`. Additions only. Tests: `kn_nats::config::tests::{a_discarded_event_calls_the_hook_before_the_next,
a_follower_without_the_hook_is_unchanged}`, `kn_module::client::tests::{an_answer_is_read_only_to_the_given_bound,
the_authority_digest_is_not_the_token}`.

## P8/41 a route's title

kn-dev spec p8/41 R27 (a security path: `crates/kn-routes/`). `ModuleRoute.title`: what the consent page calls
an OAuth resource, 1 to `MAX_TITLE_CHARS` (80) characters without a control character, only beside
`oauthResource`. `ModuleRoute` gains a field, so a consumer that builds one by hand adds it. The derived
edge route does not carry it. Vectors: `valid/oauth-resource-title`, `invalid/title-too-long`,
`invalid/title-without-oauth-resource`.
