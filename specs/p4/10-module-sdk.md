# P4.10 — The module SDK and conformance kit

> **Status:** ✅ Built (kelta-io/kn-sdk-rust#82, #84, v0.35.0; kelta-io/kn-protocol#203; kelta-io/kn-dev#547). What the build changed or left is in §10 As built. Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-13).
> Not in the README's list of security slices, but its code is on security paths: kn-sdk-rust
> `crates/kn-module/` (CLAUDE.md rule 10, spec p4/10: a module's verification of every platform
> call, M1–M14) and `crates/kn-jose/` (the async, bounded replay guard, C10 and §7). The spec gets the
> reviewer bot (§9). The code PRs merge on green under rule 10's Phase 4 exception, and each PR body names the
> security paths it touches.
> **Repos:** kn-sdk-rust (`kn-module`, `kn-conformance`, `kn-module-stub`), kn-protocol (the
> vendored contracts, the conformance report and fixtures schemas), kn-dev (`acceptance/modules/`,
> the module fixture's proxy, the reusable workflow `module-conformance.yml`) · **Extractor
> session:** the p4/10 extractor session, 2026-11-13 · **Implementer session:** the p4/10 implementer session, 2026-11-13
> **Reference:** `kelta-io/kelta` at `4d681b2a7`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).
> **Amended 2026-12-13** by spec [p5/01](../p5/01-delegated-tokens.md) C22–C28 (C24: the install's principal token on an acting route that declares `principal: true`). Not built yet.
> **Amended by p5/01 C22–C28** ([kn-dev spec p5/01](../p5/01-delegated-tokens.md), 2026-12-13): C24 (`RouteCall::principal()`, a second `PlatformClient` with the acting principal token, borrowed from the call) and C9 (the router refuses a `pth` that disagrees with the route's `principal`).

Reference paths are relative to the `kelta-io/kelta` checkout. `SDK/` = `kelta-modules/sdk-rust/`,
`BIL/` = `kelta-modules/billing/`. "Spec p4/NN" is an earlier Phase 4 slice, and its terms are used
as defined there: assertion, `Kn-Access-Token`, principal token, install, lifecycle notice, module
task, delivery, route call, port call, native module, M1–M14. The README's design calls 3, 5, 6 and
11 and its Decisions Q1–Q3 apply.

## 1. Scope

Inventory rows: none (the slice table's `—`). No row tracks the SDK; its jobs are the module
author's, and every platform behavior it speaks to is a row of slices 01–07.

Today a module author writes a Rust service on `kelta-module` (`SDK/`): it verifies the platform's
assertion, serves the protocol endpoints as an axum router, gives typed bodies, calls the platform
API with the call's token, reads credentials, completes long tasks and builds a manifest. Kelta Next
keeps those jobs on module protocol v2 (specs p4/01–07) and adds two the reference never had: a
**conformance kit** that checks any module, in any language, against the protocol, and a **stub
module** built on the SDK that passes it. This slice builds three things in kn-sdk-rust:

- **`kn-module`** (library): the manifest and call types generated from kn-protocol; the packer
  (spec p4/08 C22's bytes); the verifier (M1–M14 on `kn-jose`, M13 through the module's install
  store); typed handlers for lifecycle notices, actions (sync and async), jobs, event deliveries,
  routes (`http`, `sse`, `ws`, `public` webhooks) and port operations; the call's principal token
  and resolved settings; the platform client (records, credential reads, task completion and
  heartbeat, event publish, port calls); a `testing` feature.
- **`kn-conformance`** (library and the CLI `kn-conformance`): plays the platform against a module
  under test. It serves a JWKS and a recording platform API, signs every call with its own
  ephemeral key, and runs the checks of §3 → The checks, which slices 02–08 and 11 listed. It writes
  a JSON report. Module repos run it in CI through kn-dev's reusable workflow
  `module-conformance.yml`, and the Phase 4 gate runs it against the stub, kn-billing and kn-notify
  (slice 15).
- **`kn-module-stub`** (binary and image `ghcr.io/kelta-io/kn-module-stub`): a module on
  `kn-module` that declares one of every capability, passes every check, and records what it was
  called with in its own collection, so the black-box cases can see it.

It moves no gate suite. Its black-box cases are `acceptance/modules/tests/module-sdk.spec.ts`
(`forSlice('p4/10')`): the stub installed by URL into a real stack, exercised through the platform.
They also need slices 01–07 built and the stub served to the stack (§6, C35). Slice 15 adds them,
and `kn-conformance` as gate probes, to `acceptance/gate/p4.yaml`.

### Terms

| Term | Meaning |
|---|---|
| module service | The process that serves a module's `baseUrl` (or native address). |
| the kit | `kn-conformance`: the platform's stand-in during a conformance run. |
| version files | A module version as served: `kn-module.json`, `kn-package.json`, `ui/**`, wasm components (spec p4/01). |
| install store | The module's own record of the installs it knows and the last notice it applied to each (M13). |
| answer cache | The module's record of the answer it gave to each `Idempotency-Key` of an install. |

## 2. Behavior to keep

The jobs today's SDK does for a module author, and the reference module that uses it.

| # | Rule | Reference |
|---|---|---|
| R1 | Every call to a module is verified before any handler runs: signature, issuer, audience, lifetime with skew, method, URL with query, raw-body hash, replayed `jti`. A refusal is `401` with a generic body and the reason logged only at `debug`. | `SDK/README.md` → What the verifier checks; `SDK/src/assertion.rs` |
| R2 | The issuer's JWKS is fetched and cached; an unknown `kid` refetches at most once per 10 s; a fetch failure with no matching key answers `503`, so the platform retries. The JWKS URL may be overridden when the module reaches the platform by another route; `iss` is still checked. | `SDK/README.md`; `SDK/src/assertion.rs` |
| R3 | The tenant, the install and the acting user come only from the verified claims, never from a header. Headers a third party forwards (a webhook provider's) are exposed as untrusted, and no API reads identity from them. | `SDK/README.md` → Identity comes from signed claims only; `SDK/src/server.rs:243-263` |
| R4 | The protocol endpoints are one router. The module implements only what its manifest declares: an undeclared action or route answers `404`, a notice or event with no handler is acknowledged, health defaults to `ok`. | `SDK/src/server.rs:293-350` |
| R5 | Typed request and answer bodies for every endpoint. | `SDK/src/protocol.rs` |
| R6 | A platform client bound to the call's tenant and token: list, get, create and update records; read a declared credential; complete or heartbeat a long-running action's task. The token is valid for the call only and is never stored. | `SDK/src/client.rs:193-336`; `SDK/README.md` → Calling the platform |
| R7 | An action that outlasts one call answers `202`, works in the background, heartbeats for a fresh token, and completes its task before it expires. | `SDK/README.md` → Long-running actions; `SDK/src/client.rs:298-310` |
| R8 | A manifest builder refuses what the installer would refuse. | `SDK/src/manifest.rs`; `SDK/README.md` |
| R9 | A `testing` feature gives a signing key, signed test calls and an in-memory platform, for the module's own tests. | `SDK/src/testing.rs` |
| R10 | One access log line per request (method, path, status, duration), never the query, a header or the body. | `SDK/README.md` → Logging |
| R11 | The manifest is served unauthenticated at a well-known path, with the UI bundle's static files. | `SDK/README.md`: "`GET /.well-known/kelta-module.json` … the only unauthenticated paths" |
| R12 | A webhook handler gets the raw body and the provider's headers to verify its signature. | `SDK/src/server.rs:270-290`; `BIL/` Stripe webhook |

## 3. Deliberate changes

### The crates

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Three crates in kn-sdk-rust**, each at the workspace version: `kn-module` (library), `kn-conformance` (library plus the binary `kn-conformance`) and `kn-module-stub` (binary, `publish = false`, its `Dockerfile` beside it). `kn-module` builds on `kn-jose` (verification, the JWKS cache, signing for `testing`), `kn-routes` (`module::check` of `module-routes.json`), `kn-config` (`Secret<T>`) and axum, reqwest and tokio from the workspace. `kn-conformance` builds on `kn-module`'s types and `kn-jose`'s signer. No crate links a database, NATS or `kn-service`: a module reaches the platform only through the protocol (README → Definition of done). | yes (module authors) | One repo already holds `kn-jose` and `kn-routes`, which the verifier and the route check must equal byte for byte (spec p4/02 X7, spec p4/06 C1). A separate SDK repo would vendor them |
| C2 | **Distribution.** Authors depend on `kn-module` by git tag (`kelta-io/kn-sdk-rust`, tag `vX.Y.Z`), as every `kn-*` repo does, and on the image `ghcr.io/kelta-io/kn-conformance:<version>` (the CLI) for CI. kn-sdk-rust's CI gains two `rust-ci.yml` caller jobs with `image: true`, one per image (`working-directory` `crates/kn-conformance` and `crates/kn-module-stub`, each with its own `Dockerfile` and `image-name`), pushed on a `v*` tag; the template gains one input, `image-context` (the build context relative to `working-directory`; the callers pass `../..`, since each crate's image builds the workspace; §10). Publication to crates.io waits for the repos to go public (§5 Q1). | yes | The SDK's first outside user (README Q3) is the tenant-built module, whose owner gets read access as any `kn-*` consumer does |
| C3 | **Generated types.** `scripts/vendor-module-protocol.sh <kn-protocol checkout> <ref>` copies, byte for byte, `module/openapi.yaml`, `schemas/module/*.schema.json`, `schemas/module/examples/**`, `schemas/modules/*.json` and `schemas/ports/*.json` into `crates/kn-module/protocol/` with the ref in `protocol/SOURCE`, then regenerates `crates/kn-module/src/protocol/generated.rs` from those schemas with `typify` (a pinned version, run by the script, never by `build.rs`). The generated file is checked in. A test (`protocol::tests::generated_is_fresh`) regenerates it in memory from the vendored schemas and fails on any difference. Inbound call bodies (lifecycle notice, action, job, delivery, port call) are deserialized leniently: an unknown member is ignored. kn-protocol's schemas say `additionalProperties: false` (they bind the platform's output), so the script runs typify with an override that drops `deny_unknown_fields` on those five types, and `module/openapi.yaml` gains the sentence that a module ignores members it does not know (§7), so a platform release that adds a member never breaks a deployed module. Outbound answers and the manifest are strict (`deny_unknown_fields`). Hand-written code adds only the ergonomic layer (handler traits, newtypes for keys and ids); it never re-declares a wire member. | yes (module authors) | Rule 9: Rust types come from kn-protocol. Checked-in output keeps builds free of a code generator and reviewable; the freshness test keeps it honest. The reference typed everything by hand and drifted from its own openapi (`SDK/src/protocol.rs`) |

### Configuration and serving

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C4 | **`ModuleConfig`**, built by the module's `main()` (rule 6: explicit, validated once). Every field and its variable for `ModuleConfig::from_env()`: `issuer` `KN_MODULE_ISSUER` (required: the platform's module issuer, `{platform.public-base-url}/api/modules`, `http` or `https`, no query or fragment); `audience`, `KN_MODULE_BASE_URL` (`Audience::Base`: the module's base URL, normalized by `kn_jose::call::normalize_base_url`; a URL that does not normalize, or is not `https`, refuses to start) or `KN_MODULE_NATIVE_ID` (`Audience::Native`, `kn-native://<id>`, spec p4/07 C15), exactly one; `jwks`: default `Jwks::Public` (`{issuer}/.well-known/jwks.json`), `KN_MODULE_JWKS_URL` for `Jwks::Url` (a module that reaches the platform by another route, R2), and for a native module `Jwks::Internal { url, token }` with `KN_MODULE_JWKS_URL` and `KN_MODULE_JWKS_TOKEN_FILE` (the internal token, read from a file into `Secret<String>`, spec p4/07 C18); `api_base` `KN_MODULE_API_BASE` (default: `issuer` without its last two segments `/api/modules`); `skew_seconds` `KN_MODULE_SKEW_SECONDS` (0–30, default 30); `api_timeout_ms` `KN_MODULE_API_TIMEOUT_MS` (100–60000, default 10000); `max_replay_entries` `KN_MODULE_MAX_REPLAY_ENTRIES` (C10); `answer_ttl_seconds` and `answer_cache_bytes` `KN_MODULE_ANSWER_TTL_SECONDS`, `KN_MODULE_ANSWER_CACHE_BYTES` (C23); the caps of C20 (`KN_MODULE_MAX_*_BYTES`); `sse_keepalive_ms` `KN_MODULE_SSE_KEEPALIVE_MS` (C18); `listen` and `probe_listen` `KN_MODULE_LISTEN`, `KN_MODULE_PROBE_LISTEN` (the author's `main()` binds them; `Module::serve(config)` does both). **Scheme rule:** an overridden `jwks` URL and `api_base` must be `https`, unless the issuer itself is `http` (a dev or test stack whose public base is `http`), so an override never lowers the transport the issuer has; the module's token goes only to `api_base`. Any other `KN_MODULE_*` name, or a bad value, is an error naming the variable and never its value. | yes (module authors) | Spec p4/02 D6: a module configures one issuer. The overrides keep today's escape hatch (R2) for a module beside the platform in one cluster; M3 and M13 are amended to name it (§7) |
| C5 | **The service.** `kn_module::Module::builder(config, version)` takes the version files (C6) and the handler registrations (C11–C19), and `build()` returns an axum `Router`. `build()` fails, listing every problem, when a registration and the manifest or package disagree: a declared action, job, subscription, port operation or route (`module-routes.json`) with no handler; a handler for a key nothing declares; a sync handler for an `async` action or the reverse; a route handler whose kind (`http`, `sse`, `ws`) is not the route's. Health, lifecycle and the static version files need no registration. | yes (module authors) | R4 with the mismatch caught at the author's first run instead of at an install's plan (spec p4/04 C2 checks rows, not code). An undeclared key answering `404` is kept for calls (C9) |
| C6 | **Version files.** `kn_module::pack::pack(src) -> Packed` builds the publishable version from `kn-module.src.json` (the manifest without digests), `package/` and `ui/`: `kn-module.json` with `package.sha256` and `ui.manifest.sha256`, `kn-package.json` (spec p4/01 C21's package document: files sorted by path, RFC 8785 canonical JSON), and `ui/`. Its output equals kn-protocol's builder byte for byte on kn-protocol's vectors (spec p4/08 C22, X3). The binary `kn-module-pack <src> <out>` writes it for static hosting, refusing an existing `<out>`. At startup a service packs its embedded `src` with `baseUrl` set to `ModuleConfig::audience`'s base URL, so the manifest it serves always names the base it verifies against. `pack` refuses a manifest that `schemas/module/manifest.v2.schema.json` refuses, a `module-routes.json` that `kn_routes::module::check` refuses, a `module-settings.json` that `module-settings.v1` refuses, and every invalid example of `schemas/module/examples/invalid/` with the `constraint` and `pointer` its expectations file names. | yes (module authors) | R8, R11. One packer for Rust authors with the bytes the platform checks (spec p4/01 C14, p4/08 C22). Checking at pack time is what the reference's builder did (R8), against the contract instead of hand-written rules |
| C7 | **Unauthenticated paths: the version files only.** The router serves, with no assertion, `GET`/`HEAD` of `/.well-known/kn-module.json` (the packed manifest), `/kn-module.json` (the same bytes), `/kn-package.json` and `/ui/**` (the packed files, `Cache-Control: no-cache`, types from spec p4/01 C13's table, never from the file). Every other path, `/health` included, requires a verified call. | yes | R11. Health is signed by the platform (spec p4/04 C30), so it is never a public probe; an orchestrator's liveness probe uses a separate listener (C8) |
| C8 | **A separate probe listener.** `Module::probe_router()` answers `GET /livez` (`200` while the process runs) and `GET /readyz` (`200` once the JWKS has been fetched once or the first call arrived, `503` before). The author binds it on its own port. It serves nothing else. | no | A signed `/health` cannot be the target of a Kubernetes probe, and readiness must not wait on a JWKS the platform may not have published yet; the first call refetches anyway (M3) |

### Verification

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **Mounting.** The module router serves the base URL's path at its root: a deployment whose base URL has a path (`https://host/prefix`) strips the prefix before the module, as C35's proxy does, and the SDK verifies M9 against the base URL joined with the raw path and query it received (`kn_jose::verify`). A module mounted without the strip answers `404` to every call. **Every request below the base path runs, in order:** (1) the path is one the router serves (C7, C10–C19), else `404` with no body and no verification, so a scanner learns nothing and costs no JWKS fetch; (2) the body is read up to the endpoint's cap (C20) before anything is parsed, else `413`; (3) `kn_jose::verify::CallVerifier::verify` runs M1–M12 and M14 against the `JwksCache` of `ModuleConfig::jwks`, with the raw path and query as received (M9) and the raw bytes (M10): a refusal is `401` with no body, `CallError::Unavailable` is `503` with `Retry-After: 1`; (4) M13 (C21); (5) the endpoint's shape check (C11–C19), then the handler. A `401` is logged at `debug` with the failing check's name (`kn_jose::verify::Check::name`), never a claim value or header. The JWKS source (`kn_module::jwks`, behind `kn_jose::cache`) follows no redirect, takes at most 64 KiB, has a 5 s deadline, sends `Jwks::Internal`'s token only to that URL, and keeps the old set on failure. | yes (modules) | R1, R2, spec p4/02 M1–M14. The order is the protocol's; a refused call reads no more than its body cap and runs no handler |
| C10 | **The replay guard** (M12). kn-jose's `ReplayGuard` becomes async with three outcomes, `admit(jti, until) -> Result<Admitted, Refused>` where `Refused` is `Seen` (`401`) or `Full` (`503` with `Retry-After: 1`), and `MemoryReplayGuard` takes a bound (`max_replay_entries`, default 100000), evicting only expired entries: a full guard refuses new calls rather than forget an unexpired `jti`. This is a kn-jose change, a security path (§7); `kn_jose::verify` maps the outcomes, and kn-core's and kn-notify's callers move to the new signature in the same release. An author may pass any `ReplayGuard`, a store its replicas share among them. | yes (modules) | M12; the reference's per-process cache with its documented window, kept, with the bound made explicit (rule 8) |

### Handlers

Every handler is an `async fn(Call<'_, Body>) -> Result<Answer, Error>` registered by key. `Call`
gives `install_id()`, `tenant_id()`, `tenant_slug()`, `caller()` (`kn_jose::call::Caller`: `{sub,
user_type, source}`, information only), `idempotency_key()`, `traceparent()`, `settings()` (C25),
`platform()` (C24) and the typed `body()`. Nothing in `Call` comes from an unsigned header but
the body itself, which M10 binds (R3).

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **Actions** (`POST /actions/{key}`, spec p4/04 C4, C5). `action::<P, O>(key, handler)` for a sync action; `async_action::<P, O>(key, handler)` for one the manifest marks `async`. `P` is deserialized from `parameters` (core already checked it against the row's `inputSchema`); a failure is `400` (the task fails `States.TaskFailed`). A sync handler returns `Ok(O)` → `200 {"output": O}` (`O` must serialize to an object, checked) or `Err(ActionError::Business { name, cause })` → `200 {"error": {name, cause}}`, where `name` matches kn-protocol's error-name pattern and does not start `States.`, `Flow.`, `Port.` or `Module.` (checked; a bad name is a `500` logged as the author's bug). `Err(ActionError::Unavailable)` → `503`. An async handler gets a `TaskHandle` (C12) and returns `Ok(Accepted)` → `202`, or answers at once like a sync one, which settles the task (spec p4/04 C11). A call to an `async_action` whose body has no `task` is `400`; the SDK never answers `202` to a call without `task`. | yes (module authors) | R5, R7. The error names the flow engine reserves cannot be forged by a module (spec p4/04 C2) |
| C12 | **`TaskHandle`** (an async action's task, spec p4/04 C10–C14). It owns the task id, `expiresAt` and the current principal token (`Secret<String>`). After the `202` the SDK runs the author's work future on a `tokio` task with the handle and a `CancellationToken`. The call's `task` gives only `{id, expiresAt}` and the token is opaque (M13), so the handle heartbeats (`POST /api/module-task-heartbeats`) once right after the `202` to learn `accessTokenExpiresAt`, then whenever the token has less than half its lifetime left, and never after `expiresAt`; each answer replaces the token. `handle.platform()` gives a client with the current token, whose deadline is the least of `api_timeout` and `expiresAt` (the call that carried the task is over). `complete(output)` and `fail(name, cause)` send `PATCH /api/module-tasks/{id}`; a lost answer is retried with the same outcome (spec p4/04 C12 answers `200` to a repeat). A heartbeat or completion answered `409 MODULE_TASK_FINAL` cancels the token (the run was cancelled or the task expired), and so does `expiresAt`. The work future is dropped at `expiresAt` plus 5 s if it has not finished. A handle that is dropped without an outcome logs a `warn`; the task then expires on the platform. | yes (module authors) | R7 with no task token (spec p4/04 D1) and no work outliving its task (M13: no token kept past the task) |
| C13 | **Jobs** (`POST /jobs/{key}`, spec p4/04 C17). `job::<P, O>(key, handler)`: `Ok(O)` → `200 {"output": O}`; `Err(JobError::Transient)` → `503` (the type's retry); `Err(JobError::Failed { code })` → `422` with a JSON:API error document whose first error's `code` is `code` (`^[A-Z][A-Z0-9_]*$`), which core records as the run's `HANDLER_FAILED` code. A job has no async form. | yes (module authors) | Spec p4/04 C17's answer mapping, typed |
| C14 | **Event deliveries** (`POST /events/{key}`, spec p4/05 C11–C13, Annex A). `subscription(key, handler)` gets `Delivery { delivery_id, attempt, event }` where `event` is `Event::Record(RecordEvent { id, type, occurred_at, user_id, record, change, changed_fields, previous, payload_omitted })` or `Event::Catalog(CatalogEvent { id, type, occurred_at, user_id, payload })`, decided by the event's `type` (`record.*`) and never by a member's presence. `Ok(())` → `204`. `Err(DeliveryError::Retry)` → `503`. `Err(DeliveryError::Refuse)` → `422` (a dead letter at once, spec p4/05 C13). An unknown subscription key is `404`, never `2xx` (C9 (1) applies to it: the path is not served). | yes (module authors) | Spec p4/05 X4. Dedupe is C23's, keyed on the delivery id that is the `Idempotency-Key` |
| C15 | **Port operations** (`POST /ports/{port}/{op}`, spec p4/07 C7, C12, Annex B). `port_op::<I, O>(port, op, handler)` gets `PortCall { call_id, version, caller: {module, tier, tenant_module}, input }`. Answers as C11's sync ones (`output` or a business `error`), capped at the call's limit (C20). A call whose `version` is above the provided port's version is `400`. | yes (module authors) | Spec p4/07 X2 |
| C16 | **Health** (`GET /health`, spec p4/04 C30). Default `200 {"status": "ok"}`. `health(handler)` may answer `Health::Ok` or `Health::Down(reason)` → `503 {"status": "down"}` (the reason is logged, never sent). A health call has no token: `platform()` is `None`. | yes (module authors) | R4; spec p4/04 C30 takes only `ok` as healthy |
| C17 | **Routes** (`{method} /routes{rest}`, spec p4/06 C14–C16, C18, C19). The route is chosen by the signed `route.key` claim, never by matching the path again: `route(key, handler)` (`kind: http`), `sse(key, handler)`, `ws(key, handler)`. A claim naming a key with no handler is `404`. `RouteCall` gives `method()`, `rest()` (raw), `query()` (raw, and `query_pairs()` decoded), `body()` (the raw `Bytes`), `route()` (`{key, url, client}`), `caller()` (`Some` on a `required` route, `None` on a `public` one) and `headers()`: on a `required` route the allowlisted headers of spec p4/06 C14, typed; on a `public` route an `UntrustedHeaders` map (R3), whose `Debug` prints names only. An `http` handler returns `RouteAnswer { status, content_type, body, content_disposition? }`; the SDK refuses, as a `500` logged as the author's bug, a `3xx`, a `Content-Type` spec p4/06 C16 never passes (HTML, XML, SVG, JavaScript, CSS), and a `Content-Encoding`. `platform()` is `Some` on `http` and `sse` calls (they carry a token) and `None` on `ws`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C20: `RouteCall::acts_for()` is `true` when the `route` claim says `actsFor: "caller"`, and then `platform()` holds the caller's delegated token (on `sse` for the token's lifetime, not the stream's). | yes (module authors) | R12, spec p4/06 X2. Dispatch by the signed claim is the one the platform made; re-matching the path could pick another route |
| C18 | **Event streams** (`kind: sse`). The handler returns a `Stream` of `SseEvent { id?, event?, data, retry? }`; the SDK answers `200 text/event-stream`, writes each event as it arrives, and writes a comment line (`: keep-alive`) after `sse_keepalive` without one (default 30 s, at most 60 s, inside spec p4/06 C18's minimum idle timeout). `Last-Event-ID` reaches the handler as `last_event_id()`. The token on an `sse` call is valid for the call's token lifetime, not the stream's: a handler needing the API later in a long stream does that work in an action. | yes (module authors) | Spec p4/06 C18 and the protocol's "send a comment line as a heartbeat" |
| C19 | **WebSockets** (`kind: ws`). `ws(key, protocols, handler)`: the SDK completes the RFC 6455 handshake itself, selects the first of the module's `protocols` the caller offered (or none), adds no extension, and hands the handler a `WebSocket` (axum's). It answers a non-`GET` or a request without the upgrade headers `400`. | yes (module authors) | Spec p4/06 C19: core checks the module's `101` as a client would, so the SDK must never pick an unoffered subprotocol or an extension |
| C20 | **Body caps per endpoint** (read before verification, C9 (2)), each a `ModuleConfig` value whose default is the largest the platform can send, so a cap never refuses a valid call: notices `max_notice_bytes` 16 KiB; actions and jobs `max_call_bytes` 5 MiB (`modules.actions.max-response-bytes`' maximum 4 MiB plus the envelope); port operations `max_port_bytes` 5 MiB (`modules.ports.max-payload-bytes`' maximum 4 MiB plus envelope); deliveries `max_delivery_bytes` 2 MiB (`modules.events.max-payload-bytes`' maximum 1 MiB, a record's projection and envelope); routes the route's `maxBodyBytes` from `module-routes.json`. An answer the SDK builds is checked against the same configured cap and refused as the author's bug (`500`) when over it; the platform's own (lower, tunable) cap is the platform's to enforce. | yes (modules) | Rule 8 on the module side, rule 1 for the values: a body cap bounds what an unverified request costs, and a cap below the platform's setting would dead-letter valid deliveries |

### Installs, notices and idempotency

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **M13 through an install store.** `trait InstallStore { async fn get(&self, key: &InstallKey) -> Result<Option<InstallState>>; async fn apply(&self, key: &InstallKey, notice: &LifecycleNotice) -> Result<Applied>; }` with `InstallKey = (iss, install id)` and `InstallState { tenant_id, module_version, enabled, removed, last_sequence }`. A call other than the `installed` notice whose `(iss, sub)` is unknown, removed, or whose `tenant_id` differs from the stored one, is `401` (M13). **There is no default:** `Module::builder` requires a store for a base audience. The SDK ships `FileInstallStore` (one JSON document per install under a directory, written by a temp file and an atomic rename, for single-replica modules and the stub) and `EphemeralInstallStore` (memory, which `build()` accepts only with the `testing` feature or an explicit `allow_ephemeral()`, logging a `warn`), so a restart never silently forgets every install. A native audience has no install store: `sub` must equal the module id and the tenant claims must be present, except on `POST /credential-tests/{type}` with `scope: "platform"` (spec p4/07 C15); `build()` then requires a `TenantCheck` (`async fn active(&self, tenant_id) -> Result<bool>`, the module's own read of core, spec p4/07 C18), and a tenant that is not `ACTIVE` is `401`. A native module also wires its own `ConfigChanged` handler for `module-signing-keys` (spec p4/07 C18, rule 3) to `Module::refresh_keys()`, which refetches the JWKS and drops a `kid` no longer listed; `kn-module` links no NATS (C1), so `build()` for a native audience takes the handle's receiver (`KeyRefresh`) and refuses without it. | yes (modules) | M13: "a module that trusts several platforms keys installs by `(iss, sub)`". The store is data the module owns; the SDK only decides with it. A memory default would turn every restart into an outage that no notice repairs, since the platform sends `installed` once |
| C22 | **Lifecycle notices** (`POST /lifecycle`, spec p4/03 Annex C). The SDK applies a notice only when its `sequence` is higher than the install's `last_sequence`, calling the handler `on_lifecycle(call, notice)` first and `InstallStore::apply` after it returns `Ok`; a notice at or below `last_sequence` answers `204` without calling the handler. `Ok` is `204`. `LifecycleError::Retry` is `503`. `LifecycleError::Refuse` is `422` (the install is left `failed`, spec p4/03 C22). With no handler, every notice is `204`. `installed`, `upgraded` and `enabled` carry a token (C24, spec p4/03 Annex C); `disabled` and `uninstalled` carry none, and the call's `platform()` is `None` on them. After `uninstalled`, the install is `removed` and every later call for it is `401`. | yes (modules) | R4; spec p4/03 C22's ordering rule implemented once |
| C23 | **Idempotency on `Idempotency-Key`.** `trait AnswerCache` remembers, per `(iss, install, endpoint path, Idempotency-Key)`, the `2xx` answer the module gave, for `answer_ttl_seconds` (default 86400, at least the platform's longest retry window, spec p4/05 C25's backoff total). Only `2xx` answers are stored: a refusal (`4xx`) or a `5xx` is never replayed, so a dead letter replayed after the author's fix (the same delivery id, spec p4/05 C18), or a notice the admin re-sends by enabling, reaches the handler again. The body digest is stored with the answer: the same key with other bytes is answered `422` (`Idempotency-Key reused`), and runs no handler. A call whose key has a stored answer gets it again without running the handler; a call whose key is in flight on this replica waits for the first, at most until its own deadline (the body's `timeoutMs`, else 30 s), then answers `503` with `Retry-After: 1`. It covers actions, jobs, deliveries, port operations and notices; routes keep the caller's `Idempotency-Key` for the handler to use (C17). `MemoryAnswerCache` is the default (bounded by `answer_cache_bytes`, default 64 MiB, oldest first): losing it on a restart only lets one repeat run again, which is the window M12 already accepts. The handler also sees the key (`call.idempotency_key()`) and an action's `visitId` (spec p4/07 C20), for effects its own store must make once. | yes (modules) | Spec p4/02 M12 and p4/04 C4: "a module makes each operation idempotent on `Idempotency-Key`". The conformance checks (C30) send each call twice |

### Calling the platform

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **`PlatformClient<'call>`**, from `call.platform()` (or `TaskHandle::platform()`), borrows the call: it cannot outlive the handler, so the token is never kept past the call (M13), and a task's client lives with its handle. Base `{api_base}/{tenant_slug}/api`; `Authorization: Bearer <Kn-Access-Token>`; `Accept` and `Content-Type: application/vnd.api+json`; `traceparent` from the call; no redirect; an answer cap (8 MiB); the deadline is the least of `api_timeout` and the call's remaining time (the body's `timeoutMs` from when the call arrived), or for a task's client `expiresAt` (C12). The token is a `Secret<String>`: no `Debug`, `Display` or `Serialize`, never logged. Methods: `get`, `list` (JSON:API filters, sort, sparse fieldsets, pagination by following `links.next` only to the same origin), `create`, `update`, `delete` on any collection; `read_credential(key, purpose)` (`POST /api/module-credential-reads`, spec p4/04 C24; the answer's `secret` is an object shaped by the type's `secretSchema`, returned as `Secret<serde_json::Map<String, Value>>`, and `read_credential_as::<T>()` deserializes it into `Secret<T>`); `publish_event(event_type, payload)` (`POST /api/module-events`, spec p4/05 C22), whose `data.id` is a UUIDv5 of the call's `Idempotency-Key` and the event type unless the author sets one, and whose `run` relationship is the action call's `runId` by default (spec p4/05 C23); `port_call(port, op, input)` (`POST /api/port-calls`, spec p4/07 C8), whose `idempotencyKey` defaults to the call's `Idempotency-Key`; `complete_task`, `fail_task`, `heartbeat_task` (used by C12). An error answer is `ClientError::Api { status, errors }` with the JSON:API error objects; `is_transient()` is true for `408`, `425`, `429`, `5xx` and a timeout. | yes (module authors) | R6. Spec p4/02 M13: the token is used only toward `{public base}/{slug}/api/…`. A default idempotent event id and port key make a retried call repeat its effects' keys, so the platform dedupes them (spec p4/05 C22, p4/07 C11). Amended by spec [p5/01](../p5/01-delegated-tokens.md) C27 (2026-12-13): a route that declares `principal` also has `RouteCall::principal()`, a `PlatformClient<'call>` with the install's principal token (`Kn-Principal-Token`), under the same rules |
| C25 | **Settings on each call.** `call.settings()` is the body's resolved `settings` object (spec p4/04 C21) as `&Map`; `call.settings_as::<S>()` deserializes it (a failure is `500`, the author's type disagreeing with its own `module-settings.json`). Settings are never read from anywhere else. | yes (module authors) | Spec p1/04 C21: no module reads the platform's settings tables |

### Testing

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C26 | **`kn_module::testing`** (feature `testing`, dev-dependencies only; a build of `kn-module` with it outside tests is not refused, but the docs say never): `TestPlatform`, an in-process stand-in that serves a JWKS, signs calls with a fresh key (`kn_jose::SigningKey::generate`) exactly as core does (`kn_jose::call::CallClaims::bind`), and records the API calls a module makes, answering them from an in-memory store (records by collection, credentials, tasks, events, port answers set by the test); `TestPlatform::install(&router)` sends the `installed` notice; `call_action`, `call_job`, `deliver`, `call_port`, `call_route`, `notice` build and send one signed call to a router (no socket) and return the answer. It is the same code the kit uses (C27). | yes (module authors) | R9, generalized: one signer for the author's tests, the kit and the stub, all equal to core's |

### The conformance kit

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **`kn-conformance run`** plays the platform. Arguments: `--manifest <url or path>` (the version under test; with a URL, the version files are fetched from beside it, as core does, spec p4/01 C14); `--target <url>` (where to send calls; default the manifest's `baseUrl`; a native module's address); `--native <moduleId>` (sign for `kn-native://<id>`, no token, spec p4/07 C15); `--issuer <url>` (the issuer the module under test is configured to trust) and `--listen <addr>` (where the kit serves that issuer's JWKS, `GET /internal/modules/module-call-jwks` behind `--internal-token-file` for a native module, and the recording platform API); `--fixtures <path>` (C29); `--only <check>…`, `--skip <check>…`; `--report <path>`. The kit generates its signing keys at start and never writes them. It first sends an `installed` notice for a fresh install (an http module), then runs the checks. Each call is built with `kn_jose::call` as core builds it (C26), sent with a 30 s deadline (65 s for an `sse` route, whose check waits up to 60 s for a write) and a 1 MiB answer cap, and recorded. Exit `0` when every selected check passes, `1` when one fails or errs, `2` on a usage error. | yes (module authors) | README design call 11: conformance is the contract test, black-box against any module URL, in any language |
| C28 | **`kn-conformance version <dir or url>`** runs the static checks only (C30 → Version) on version files, with no module running: for a static host, and as the first step of `run`. | yes | A version a module repo publishes is checked before anything serves it |
| C29 | **Fixtures** (`kn-conformance.json`, kn-protocol `schemas/modules/conformance-fixtures.v1.schema.json`, kept in the module repo, never in the package): per action `parameters` (and `expect: output \| error`), per job `parameters`, per subscription an `event` (record or catalog shape), per port operation `input`, per route a `request` (`method`, `rest`, `query`, `headers`, `body` as text or base64) and, for a `public` route, `sign: {header, scheme: "hmac-sha256-hex" \| "hmac-sha256-base64", secret, payload: "body" \| "timestamp.body"}` plus the credential the module reads to verify it (served by the recording API), and `settings` for every call. A capability with no fixture is called with `{}` and passes with any valid answer shape. | yes (module authors) | The kit cannot invent a valid input for an author's schema; the author states one, outside what the platform applies |
| C30 | **The checks**, each with an id the report and `--only` use. A check that the version does not need (no routes, no async action) is `skipped`, never `passed`. **Version** (static): `version.manifest-schema`, `version.digests` (manifest pins equal the package document's and the UI manifest's `sha256`), `version.package-document` (canonical JSON, sorted), `version.module-routes` (`kn_routes::module::check`), `version.settings` (`module-settings.v1`), `version.tool-rows` (every action has its `flow-tools` row and every job its `job-types` row, keyed `<id>.<key>`, spec p4/04 C2, C15), `version.ui` (U1–U10 of spec p4/08 Annex D against the module surface vendored with the kit, X3), `version.wasm-components` (each component's imports and exports against kn-protocol's `wit/vectors/` rules, spec p4/11 → The conformance stub). **Authentication** (spec p4/02 X7, p4/06 X2), each sent to one path of every kind the module serves (a notice, an action, a job, a delivery, a port operation, a route, health): `auth.valid` admitted; `auth.tampered-body`, `-method`, `-url`, `-query`, `-content-type`, `-idempotency-key`, `-access-token` each `401`; `auth.expired`, `auth.future-iat`, `auth.long-lifetime` `401`; `auth.replayed-jti` `401`; `auth.alg-none`, `auth.alg-hs256`, `auth.typ`, `auth.crit`, `auth.no-kid` `401`; `auth.other-audience`, `auth.other-issuer`, `auth.kpv` `401`; `auth.unknown-kid-refetches` (the kit rotates a new key into its JWKS and signs with it: admitted, and the kit saw one more JWKS fetch); `auth.jwks-down-unknown-kid` (the kit's JWKS answers `500` and an unknown `kid` is used: `503`; a module rate-limits unknown-`kid` refetches, kn-jose for 10 s after its last fetch, so the kit waits 10 s after its last JWKS fetch and then resends, each time with a fresh `jti`, for up to 30 s until it sees `503`; `401` all that time fails the check); `auth.route-claim-missing` and `auth.route-claim-elsewhere` (M14) `401`; `auth.unknown-install` (a valid call for an install never introduced: `401`, M13; http modules only). **Lifecycle**: `lifecycle.installed` `2xx`; `lifecycle.repeat` (the same notice again: `2xx`, no new API write recorded); `lifecycle.stale-sequence` (a lower `sequence`: `2xx`, no effect); `lifecycle.disabled-no-token` (`2xx` to a notice without `Kn-Access-Token`); `lifecycle.uninstalled-forgets` (after `uninstalled`, an action call is `401`; run last). **Actions** (spec p4/04 X5): `action.answer-shape` (`200` with exactly `output` (an object) or `error` (a valid, unreserved name)); `action.idempotent` (the same call twice: the same answer and no second API write); `action.async-202-only-with-task` (an `async` action may answer `202` only to a call with `task`; a call without `task` is not `202`); `action.async-completes` (after `202`, the module completes or fails the task through the kit's API before `task.expiresAt`, which the kit sets 60 s ahead). **Jobs**: `job.answer-shape` (`200 {"output"}`, `422` with a first error `code`, or `503`), `job.idempotent`. **Events** (spec p4/05 X4): `event.delivered` (`2xx`), `event.idempotent` (a repeat with the same `Idempotency-Key`: `2xx`, no second write), `event.unknown-subscription` (`404`). **Ports** (spec p4/07 X2): `port.answer-shape`, `port.idempotent`. **Health**: `health.ok` (`200 {"status": "ok"}` to a call without `Kn-Access-Token`). **Routes** (spec p4/06 X2): `route.raw-body` (a fixture body with every byte value, on a `public` route: the module's verification of its fixture signature passes, so the bytes arrived as sent); `route.answer-media` (the answer's `Content-Type` is one spec p4/06 C16 can pass, no `Content-Encoding`, no `3xx`); `route.sse-stream` (an `sse` route answers `text/event-stream` and writes within 60 s); `route.ws-handshake` (a `ws` route answers `101` with a correct `Sec-WebSocket-Accept`, an offered subprotocol or none, no extension). **Token use** (spec p4/02 M13): `token.only-to-the-api` (what the kit can see: it gives every call a distinct token; every request bearing one that reaches the kit is on `{api base}/{slug}/api/…`, none arrives after that call's answer, or after the task's outcome for an async action, and none bears a token from another call; a request sent elsewhere is outside what the kit can observe, and module repos that want it run the module with egress denied except to the kit). | yes (module authors) | The union of the conformance cases slices 02 (X7), 04 (X5), 05 (X4), 06 (X2), 07 (X2), 08 (X3) and 11 handed to this slice, plus the lifecycle and token rules those cases rest on |
| C31 | **The report** (`--report`, kn-protocol `schemas/modules/conformance-report.v1.schema.json`): `{kit: {version, protocol}, module: {id, version, manifestSha256, native}, startedAt, checks: [{id, outcome: passed \| failed \| skipped \| error, detail, calls: [{method, path, status, ms}]}], passed: bool}`. `detail` is the kit's own text, never a body, a header value, a token or a key. The terminal output is one line per check. | yes | The gate (slice 15) keeps reports as evidence; the secret scan (spec p3/16 C2) finds nothing to drop, since no token, secret or key is in one |
| C32 | **`module-conformance.yml`** (kn-dev, reusable, beside `rust-ci.yml`): inputs `image` (the module image, built by the caller's own job and loaded, or a digest), `module-env` (the variables that tell the module its issuer, base URL and JWKS, with plain `{issuer}` and `{base-url}` placeholders the workflow substitutes (not `${{ }}`, which Actions would evaluate in the caller); kn-module modules need none), `fixtures` (path in the caller's checkout), `native` (optional), `kit-version` (the `kn-conformance` image tag). It starts the kit and the module on one Docker network on the node (as `postgres: true` does), runs `kn-conformance run`, uploads the report, and fails on exit `1` or `2`. Every step has a timeout. kn-sdk-rust's CI runs the kit against the stub (C34) in its own tests, not through this workflow. | yes (module repos) | Each module repo's CI runs it (the slice table), without each repo learning the kit's arguments |

### The stub module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C33 | **`kn-module-stub`**: module id `conformance-stub`, a tenant-tier module on `kn-module`, configured by `ModuleConfig::from_env()`, listening on `KN_MODULE_LISTEN` (default `0.0.0.0:8080`, plain HTTP: TLS is the network's, C35) with its probe listener on `KN_MODULE_PROBE_LISTEN`, and keeps its installs in a `FileInstallStore` under `/var/lib/kn-module-stub` (a volume, so a restart of the stub forgets no install, C21). Its package adds the collections `conformance_stub_calls` (fields `kind`, `key`, `idempotencyKey`, `detail` (JSON)) and `conformance_stub_items` (field `label`), which a case writes so the stub is told, the credential type `conformance-stub-hmac` (its own, `testable: false`, spec p4/04 C22) and these capabilities: actions `echo` (sync: answers `{"echo": parameters, "settings": settings}`), `fail` (answers the business error `Stub.Failed`), `slow` (async: `202`, heartbeats once, completes with `{"done": true}`), `publish` (publishes `conformance-stub.pinged` with the call's `runId`), `notify` (calls the port `kn-notify.send` with its parameters; the port is `requires` with `optional: true`); job `tick`; subscriptions `records` (record events of its collection `conformance_stub_items`) and `pings` (`conformance-stub.pinged`); event type `conformance-stub.pinged` (triggerable); port `conformance-stub.echo` v1 (op `echo`); routes `hello` (`GET /hello`, `required`), `stream` (`sse`, `GET /stream`, `required`, three events), `socket` (`ws`, `GET /socket`, `required`, echoes, subprotocol `conformance-stub.v1`), each with permission `API_ACCESS`, which every install's principal and every signed-in user holds (spec p4/02 C15), and `hook` (`POST /hook`, `public`, `maxBodyBytes` 65536: verifies `Stub-Signature: sha256=<hex HMAC of the raw body>` with the secret of its credential `hook-secret` of type `conformance-stub-hmac`, read through the API per call); one setting `greeting` (string, default `"hello"`). Every handler that has a token first writes one `conformance_stub_calls` record (`kind` the endpoint, `key`, `idempotencyKey`, `detail` the parameters, settings and caller it saw, never a token) as its principal, so an observer reads what it was called with through the API. Its permissions: `objects` `read` and `create` on `conformance_stub_calls`, `read` on `conformance_stub_items`; `system` `[]`. Its `credentials`: `hook-secret` of type `conformance-stub-hmac`, whose secret schema is `{key: string}` and which has no properties.

Its tool rows (spec p4/04 C2, C15): `conformance-stub.echo` `inputSchema` `{word: string}` (required), `outputSchema` `{echo: object, settings: object}`, `errors` `[]`; `conformance-stub.fail` `inputSchema` `{}`, `errors` `["Stub.Failed"]`; `conformance-stub.slow` `inputSchema` `{}`, `outputSchema` `{done: boolean}`; `conformance-stub.publish` `inputSchema` `{}`, `outputSchema` `{eventId: string}`; `conformance-stub.notify` `inputSchema` the port `kn-notify.send`'s input, `outputSchema` its output; job type `conformance-stub.tick` `parametersSchema` `{n: integer}`. What each handler records and answers (the cases rely on it): a notice that carries a token (`installed`, `upgraded`, `enabled`) records `detail` `{installId, sequence, enabled}` (`kind` `lifecycle`, `key` the event); `disabled` and `uninstalled` have no token, so they record nothing; `echo` and `notify` record `{runId, parameters, settings}`; `publish` records `{runId, publishedRun, eventId}` (the run it named on the publish and the event's id) and answers `{eventId}`; `slow` records a `task` record `{runId, heartbeat: true}` after its heartbeat; `tick` records `{parameters}` with the run's `Idempotency-Key`; `records` records `{recordId, change}`; `hello` answers `200` JSON `{query, caller, route}` (the raw query, the `caller` claim, the `route` claim); `hook` answers `204` to a valid signature and `400` to any other; `stream` writes `data: 1`, `data: 2`, `data: 3` and closes; `notify` answers the port's `output`. | yes (to the gate and the cases) | README design call 11: "a stub module that passes them". Every capability once, observable through the platform's own API |
| C34 | **Two versions, two manifests.** The stub serves its main version at `/.well-known/kn-module.json` (with a `baseUrl`), and a wasm-only version `conformance-stub-wasm` at `/wasm/kn-module.json` (no `baseUrl`, so it is `active` at once, spec p4/03 C21) whose package declares spec p4/11's stub component and bundle as hooks and validators on its own collection. The main version has no wasm capability, so its cases need no slice 11. kn-sdk-rust CI runs `kn-conformance run` against the stub, in-process, with the stub's fixtures file `crates/kn-module-stub/kn-conformance.json`, and requires every check `passed` but `version.ui` (it ships no UI) and, for the main version, `version.wasm-components` (it has none), which are `skipped`; a second run with `--manifest` the wasm-only version runs the version checks on it, `version.wasm-components` included. | yes | Spec p4/11 → The conformance stub said the stub module declares the wasm stubs; a wasm-only second version keeps that without making every SDK case wait on the sandbox's bindings. Amends spec p4/11's sentence (§8) |
| C35 | **How a stack reaches the stub.** The module fixture (`acceptance/modules/support/module-fixture.mjs`) gains `proxy(prefix, upstream)`, which returns the prefix's URL: every request below the fixed path `prefix` (here `/conformance-stub`, not a random space: the stub's base URL is configured before it starts) is forwarded to `upstream` (plain HTTP) with its method, raw path below the prefix and raw query taken from `req.url` unparsed (no `new URL()`, which would normalize the path and break M9), headers and body bytes unchanged and streamed (no buffer, no cap: a route's `maxBodyBytes` may be 4 MiB), and the answer streamed back unchanged; WebSocket upgrades are tunnelled. The proxy records nothing: no request, header or body reaches the fixture's call log, so no token or assertion is kept. The stub is configured with `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/conformance-stub`, so the stack fetches and calls it through the fixture's existing TLS, CA and egress entry (spec p4/01 → Test stacks), and the cases read `CONFORMANCE_STUB_URL` (the stub's own address, for the proxy). Locally the stub runs as a container next to the stack (its port on `127.0.0.1`); in the gate, slice 15 adds it to the Phase 4 overlays on the stack's network. The stub's `KN_MODULE_JWKS_URL` and `KN_MODULE_API_BASE` point at the edge's address on that network. | no | No new CA, name or egress entry is trusted by core for the stub: it sits behind the one test host core already trusts. A direct TLS listener would need its own name-constrained CA in the bundle (a security path, CLAUDE.md rule 10 → `github-stand-in/certs/`) for no extra coverage |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `/kelta/v1/*` paths, `Kelta-*` headers, `aud` = module id, hex `body_sha256`, `GET /.well-known/kelta-module.json` | Module protocol v2 (specs p4/01–07); Guiding rule 1 | `SDK/README.md`; `SDK/src/server.rs` |
| Synchronous HTTP hooks (`ModuleHandlers::hook`, `Hook`, `FailurePolicy`) | README design call 6: a write hook runs in wasm (spec p4/11's guest SDK) | `SDK/src/server.rs:306-314`; `SDK/src/manifest.rs:238-300` |
| The entitlements handler as an SDK concept | A port operation (C15); kn-billing's `entitlements` port is slice 13 | `SDK/src/server.rs:320-328` |
| The task token in `complete_task(&task.token, …)` | Spec p4/04 C10: the task id and the principal token | `SDK/src/client.rs:298-310` |
| `GET /api/modules/self/credentials/{name}` | Spec p4/04 C24: `POST /api/module-credential-reads` | `SDK/src/client.rs:283-296` |
| A manifest builder in Rust code | C6: `kn-module.src.json` checked against the contract; a module's capabilities are data the platform reads, so they stay a file the kit and core read too | `SDK/src/manifest.rs` |
| A manifest field for collections and fields (`CollectionSpec`, `FieldSpec`) | README design call 1: they are package files | `SDK/src/manifest.rs:98-170` |
| `Actor::is_initiator()` / `is_fallback()` as authorization | `caller` adds no authority (spec p4/02 C8); an action that must run only for a user's own request declares its `permission` (spec p4/04 C7) | `SDK/README.md` → Identity |

## 5. Open questions

- **Q1 (product, not blocking Phase 4). Where do outside module authors get the SDK?** kn-sdk-rust is
  private, so the tenant-built module's owner (README Q3) needs read access, and no third party can
  depend on `kn-module` today. *Recommendation:* in Phase 4, a read-only deploy key per outside
  author's repo, as `KN_DEPLOY_KEYS` does for `kn-*` repos; `kn-module`, `kn-jose`, `kn-routes` and
  `kn-config` go to crates.io, and the `kn-conformance` image to a public registry, when the repos go
  public or the marketplace opens (Phase 8). Nothing in Phase 4 waits on it: kn-billing is a
  `kelta-io` repo.

Design calls this spec makes, open to review:

- **D1. Handlers by key, checked against the manifest at build** (C5), not one trait with `404`
  defaults (the reference). A declared capability with no code, or code nothing declares, fails the
  author's first run instead of a tenant's install.
- **D2. The manifest is a file, not a builder** (C6). The platform, the kit and the SDK read one
  document checked against one schema; a Rust builder would be a second definition of it.
- **D3. Stores are traits the module owns** (C10, C21, C23). The SDK decides with the install
  store, the answer cache and the replay guard; the module owns where they live. The replay guard and
  the answer cache default to bounded memory, since losing them on a restart costs one repeat at
  most; the install store has no default, because forgetting it makes every call `401` until a
  reinstall. `FileInstallStore` covers a single replica.
- **D4. The kit is a platform stand-in, not a proxy in front of core.** It signs with its own key and
  serves its own JWKS and API, so it runs in any repo's CI with no stack, and it can make every fault
  (a rotated key, a JWKS outage, a tampered byte) that core never makes on purpose.
- **D5. The stub behind the fixture's proxy** (C35), so the stack trusts nothing new.
- **D6. Generated types checked in, regenerated by a script** (C3), not generated in `build.rs`: no
  code generator in every author's build, and a reviewable diff on every protocol bump.

Hand-offs to other slices:

- **X1. Slice 12** (kn-billing) builds on `kn-module`, runs `module-conformance.yml` in its CI, and
  ships `kn-conformance.json` with a Stripe-signed webhook fixture (`stripe-mock`'s test secret).
- **X2. Slice 15** adds to the Phase 4 overlays the stub container (C35) and runs, as gate probes,
  `kn-conformance run` against the stub (http), kn-billing (http) and kn-notify (`--native
  kn-notify`). For kn-notify the kit must be the JWKS source: a gate-only kn-notify replica whose
  module-call JWKS comes from the kit's `/internal/modules/module-call-jwks` (a kn-notify bootstrap
  value `KN_NOTIFY_MODULE_CALL_JWKS_URL`, set only in that replica's overlay), and whose M13 tenant
  check passes for a tenant `--fixtures` names. Slice 15 adds the value to kn-notify, with a test
  that the default is core's internal route. It redirects kn-notify's trust, so it follows the
  `KN_TLS_EXTRA_CA_FILE` pattern: `kn/tests/compose.rs` asserts only the gate overlay sets it, and
  kn-notify logs a `warn` at startup when it is set.
- **X3. kn-notify** may move its own verification (`src/module_calls.rs`, spec p4/07 C18) onto
  `kn-module`'s native audience after this slice, with its tenant check as the `TenantCheck` and its
  `ConfigChanged` handler calling `Module::refresh_keys()` (C21, C5). It is not this slice.
- **X4. kn-sdk-web** gets no JavaScript module SDK in Phase 4: no module today is written in
  JavaScript, and the kit checks a module in any language. One slice when the first one is.

## 6. Test map

### Black-box (`acceptance/modules/tests/module-sdk.spec.ts`, `forSlice('p4/10')`)

Every case installs the stub by URL (`{MODULE_FIXTURE_ORIGIN}/conformance-stub/.well-known/kn-module.json`)
through the fixture's proxy (C35), so the file skips without `CONFORMANCE_STUB_URL` and until slices
p4/01–p4/06 are built; the cases marked ‡ also need p4/07. The install happens once in `beforeAll` and
is uninstalled in `afterAll`. What the stub saw is read from its `conformance_stub_calls` records
through the API (C33).

| Rule | Case |
|---|---|
| R11, C6, C7, C22 | `the stub installs by URL from its own manifest and acknowledges its installed notice` |
| R1, C9 | `a call the platform did not sign is refused by the stub with 401` |
| R5, C11, C24, C25 | `a flow task runs the stub's echo action with its parameters and the install's settings` |
| C11 | `the stub's business error is caught by its name` |
| R7, C12 | `the stub's async action heartbeats and completes its task, and the run continues` |
| C13 | `a run of the stub's job type reaches its job handler` |
| C14, C23 | `a record event reaches the stub's subscription once` |
| C24 | `the stub publishes an event that starts a flow, linked to the action run` |
| R3, C17 | `a required route on the stub answers through the edge with its caller` |
| R12, C17, C24 | `the stub's public webhook verifies a signature over the raw body with its credential` |
| C18 | `the stub's sse route streams its events through the edge` |
| C19 | `the stub's ws route echoes through the edge with its subprotocol` |
| C16 | `an on-demand health check reaches the stub without a token` |
| C15, C24 ‡ | `the stub's notify action reaches kn-notify through a port call` |
| C22 | `disable then enable reaches the stub's lifecycle handler, with a token on enabled only` |

### Internal (kn-sdk-rust)

| Rule | Test |
|---|---|
| C3 | `kn_module::protocol::tests::generated_is_fresh`; `::inbound_bodies_ignore_unknown_members`; `::answers_refuse_unknown_members`; `::every_openapi_example_round_trips` |
| R2, C4 | `kn_module::config::tests::from_env_names_the_bad_variable_never_its_value`, `::unknown_kn_module_variable_is_refused`, `::every_field_round_trips_through_from_env`, `::api_base_derives_from_the_issuer`, `::a_base_that_does_not_normalize_refuses`, `::overrides_must_be_https_unless_the_issuer_is_http`; `kn_module::verify::tests::iss_is_checked_with_a_jwks_override` |
| R4, C5 | `kn_module::builder::tests::missing_and_undeclared_handlers_are_listed`, `::sync_for_async_is_refused`, `::route_kind_must_match` |
| R8, C6 | `kn_module::pack::tests::kn_protocol_vectors_byte_for_byte` (spec p4/08 C22's vectors), `::invalid_examples_refused_with_their_expectations`, `::routes_and_settings_are_checked`, `::existing_out_dir_is_refused` |
| R11, C7, C8 | `kn_module::router::tests::version_files_are_the_only_unsigned_paths`, `::probe_router_serves_only_probes`; `kn_module::pack::tests::startup_pack_sets_the_base_url` (C6) |
| R1, R2, R10, C9 | `kn_module::jwks::tests::no_redirect_cap_and_deadline`, `::internal_token_only_to_its_url`; `kn_module::router::tests::mounted_at_the_base_path`, `::module_call_vectors` (every vector of kn-protocol `module-call-vectors.json` through the router: `401`, `503` or admitted), `::unserved_path_is_404_without_a_jwks_fetch`, `::body_over_the_cap_is_413_before_verification`, `::refusal_logs_the_check_never_a_value`, `::access_log_has_no_query_header_or_body` |
| C10 | `kn_module::verify::tests::a_full_replay_guard_answers_503`; kn-jose `verify::tests::full_guard_is_unavailable_not_replayed`, `::bounded_guard_evicts_only_expired` |
| R5, C11 | `kn_module::actions::tests::answer_shapes`, `::reserved_error_names_are_refused`, `::async_without_task_is_400`, `::parameters_that_do_not_deserialize_are_400` |
| R7, C12 | `kn_module::task::tests::first_heartbeat_learns_the_token_expiry`, `::heartbeats_at_half_life_never_past_expiry`, `::task_client_deadline_is_the_task_expiry`, `::task_final_cancels_the_work`, `::outcome_is_retried_with_the_same_body`, `::work_is_dropped_after_expiry`, `::dropped_handle_warns` |
| C13 | `kn_module::jobs::tests::answer_mapping` |
| C14 | `kn_module::events::tests::record_and_catalog_by_type`, `::unknown_key_is_404`, `::answer_mapping` |
| C15 | `kn_module::ports::tests::answer_shapes`, `::a_newer_version_than_provided_is_400` |
| C16 | `kn_module::health::tests::default_ok_and_down_is_503_without_reason` |
| R3, R12, C17 | `kn_module::routes::tests::dispatch_by_the_route_claim`, `::public_headers_are_untrusted_and_debug_prints_names`, `::refused_answer_types_and_encodings`, `::raw_body_reaches_the_handler`, `::ws_calls_have_no_platform_client` |
| C18 | `kn_module::routes::tests::sse_keepalive_inside_the_idle_window` |
| C19 | `kn_module::routes::tests::ws_picks_only_an_offered_subprotocol_and_no_extension` |
| C20 | `kn_module::router::tests::caps_per_endpoint`, `::caps_follow_the_config`, `::answer_over_the_configured_cap_is_500` |
| C21 | `kn_module::installs::tests::unknown_removed_and_other_tenant_are_401`, `::native_checks_sub_and_scope`, `::build_requires_an_install_store`, `::ephemeral_store_only_when_allowed_and_warns`, `::file_store_survives_a_restart`, `::native_requires_a_tenant_check`, `::native_refresh_drops_a_discarded_kid` |
| C22 | `kn_module::lifecycle::tests::sequence_order_and_repeats`, `::refuse_is_422_and_retry_503`, `::token_on_enabled`, `::no_token_on_disabled_and_uninstalled` |
| C23 | `kn_module::idempotency::tests::a_repeat_replays_the_answer`, `::in_flight_duplicate_waits_until_its_deadline_then_503`, `::only_2xx_answers_are_stored`, `::a_replayed_dead_letter_runs_the_handler_again`, `::same_key_other_body_is_422`, `::bounded_oldest_first` |
| R6, C24 | `kn_module::client::tests::client_cannot_outlive_the_call` (a `compile_fail` doc test), `::deadline_is_the_least`, `::credential_secret_is_a_secret_object`, `::no_redirect_and_answer_cap`, `::token_is_never_debug_printed`, `::publish_defaults_id_and_run`, `::port_call_defaults_idempotency_key`, `::next_link_only_to_the_same_origin` |
| C25 | `kn_module::call::tests::settings_as_typed` |
| R9, C26 | `kn_module::testing::tests::signed_calls_equal_core_claims` (against `kn_jose::call` vectors) |
| C27, C28, C30 | `kn_conformance::tests::stub_passes_every_check` (in-process stub, both versions); `::each_check_fails_against_a_module_that_breaks_it` (a `testing` module per check that breaks exactly that rule: the check fails and no other does; run in the listed order, so `auth.jwks-down-unknown-kid` follows `auth.unknown-kid-refetches`); `::native_mode_signs_kn_native_and_sends_no_token`; `kn_conformance::cli::tests::exit_codes` (`0`, `1`, `2`), `::version_runs_without_a_module` |
| C29 | `kn_conformance::fixtures::tests::schema_and_defaults` |
| C31 | `kn_conformance::report::tests::matches_the_schema`, `::no_secret_in_a_report` (the kit's keys, the fixture secret and every token absent from the bytes) |
| C33, C34 | `kn_module_stub::tests::package_and_manifests_pack`, `::every_handler_logs_its_call`, `::wasm_version_has_no_base_url` |
| C1, C2 | the two `rust-ci.yml` caller jobs with `image: true`, one for `kn-conformance` and one for `kn-module-stub` (CI) |

### Internal (kn-dev)

| Rule | Test |
|---|---|
| C32 | `ci-template-selftest.yml` gains `module-conformance.yml`: actionlint, the timeout rule, and a run against the stub image (its `module-env` using the `{issuer}` and `{base-url}` placeholders) that passes and one against a broken stub that fails |
| C35 | `acceptance/modules/support/module-fixture.test.mjs › proxy forwards raw path, query, headers and body and streams the answer`, `› proxy does not record or cap the body`, `› proxy tunnels a websocket` |

## 7. Contracts touched

kn-protocol:

- New `schemas/modules/conformance-report.v1.schema.json` (C31) and
  `schemas/modules/conformance-fixtures.v1.schema.json` (C29), with examples and their test in
  `scripts/`.
- `module/openapi.yaml`: the text of "Authenticating the platform" names `kn-conformance` as the
  check of M1–M14, and the lifecycle text says a module answers `422` to refuse (any status but the
  retryable ones refuses; `422` is the SDK's choice, not a new rule). M3 and M13 name the one
  operator-configured internal JWKS URL and API base (`https` unless the issuer is `http`), as spec
  p4/02 is amended here (C4). A sentence says a module ignores body members it does not know: the
  schemas' `additionalProperties: false` binds what the platform sends today, not what a module
  accepts (C3).
- Nothing else changes: the SDK and the kit consume the contracts slices 01–08 and 11 published.

kn-sdk-rust: `kn-module`, `kn-conformance`, `kn-module-stub` (new); the images `kn-conformance` and
`kn-module-stub`. **`kn-jose` changes (a security path, rule 10):** `ReplayGuard` becomes async with
`admit -> Result<Admitted, Refused>` (`Seen` or `Full`), `MemoryReplayGuard` takes a bound and evicts
only expired entries, and `CallVerifier` maps `Full` to `Unavailable` (`503`) (C10). kn-core and
kn-notify move to the new signature when they bump the pin; the PR body names the path.

kn-dev: `acceptance/modules/tests/module-sdk.spec.ts`, `support/stub.ts`, the fixture's `proxy`
(C35); `.github/workflows/module-conformance.yml` (C32).

## 8. Docs to update

- kn-sdk-rust `CLAUDE.md` (the three crates' rows), `crates/kn-module/README.md` (the author's guide:
  a minimal module, the stores, the token rule, testing), `crates/kn-conformance/README.md` (running
  the kit, fixtures, the checks).
- kn-dev `CLAUDE.md` → CI: `module-conformance.yml`; rule 10 already lists `crates/kn-module/`.
- Spec p4/11 → The conformance stub: "The stub module of slice 10's `kn-conformance` declares them"
  becomes "the stub's wasm-only version `conformance-stub-wasm` declares them" (C34), in this
  slice's kn-dev PR.
- `acceptance/modules/README.md`: the stub, `CONFORMANCE_STUB_URL`, the proxy.
- `specs/p4/README.md`'s slice table and this status line.

## 9. Review

The reviewer bot reviewed this spec on its PR (kelta-io/kn-dev#541, 2026-11-13): 8 major and 12
minor findings. Every one is taken.

| # | Finding | Answer |
|---|---|---|
| 1 major | C10 did not match kn-jose's replay guard (unbounded, `bool`, sync); §7 understated the kn-jose change | Taken. kn-jose's guard becomes async with `Seen` / `Full` outcomes and a bound that evicts only expired entries; `Full` is `503`. §7 and the status line name the kn-jose change as a security path; kn-jose tests added |
| 2 major | C23 replayed cached refusals, so a dead letter replayed after a fix never reached the handler; no body digest; unbounded wait | Taken. Only `2xx` answers are stored; the body digest is kept and a reused key with other bytes is `422`; the in-flight wait is bounded by the call's `timeoutMs` (else 30 s), then `503`. Tests `::a_replayed_dead_letter_runs_the_handler_again`, `::same_key_other_body_is_422` |
| 3 major | A memory install store default cannot recover after a restart | Taken. No default store: `build()` requires one. `FileInstallStore` ships; the memory store needs `testing` or `allow_ephemeral()` and warns. The stub uses `FileInstallStore` on a volume. D3 rewritten |
| 4 major | The JWKS and API overrides contradicted M3 and M13 and allowed plain HTTP | Taken. Both overrides must be `https` unless the issuer is `http`; spec p4/02 M3 and M13 are amended in this PR to name the one operator-configured internal route; kn-protocol's text follows (§7). Tests `::overrides_must_be_https_unless_the_issuer_is_http`, `::iss_is_checked_with_a_jwks_override` |
| 5 major | The native audience left the tenant check to the handler and could not drop a discarded key | Taken. `build()` for a native audience requires a `TenantCheck` and a `KeyRefresh` receiver that the module's `ConfigChanged` handler drives through `Module::refresh_keys()`. X3 depends on both. Tests `::native_requires_a_tenant_check`, `::native_refresh_drops_a_discarded_kid` |
| 6 major | C12 could not learn the first token's expiry; a task client's deadline would be zero after the `202` | Taken. The handle heartbeats right after the `202`, then at half-life; a task client's deadline is the least of `api_timeout` and `expiresAt`. Tests `::first_heartbeat_learns_the_token_expiry`, `::task_client_deadline_is_the_task_expiry` |
| 7 major | `auth.jwks-down-unknown-kid` would see `401` inside the 10 s refetch limit | Taken. The kit waits 10 s after its last JWKS fetch, then resends for up to 30 s until it sees `503`; the per-check test runs the checks in their listed order |
| 8 major | `${{ }}` placeholders in C32 would be evaluated by Actions in the caller | Taken. Plain `{issuer}` and `{base-url}`, substituted by the workflow; the selftest uses them |
| 9 minor | Stub variables and several `ModuleConfig` fields were outside C4 | Taken. C4 lists every field with its variable (listen addresses, the internal JWKS token file, the caps, the cache and guard bounds). Test `::every_field_round_trips_through_from_env` |
| 10 minor | Body caps were tied to platform defaults (rule 1) | Taken. Every cap is a `ModuleConfig` value defaulting to the platform setting's maximum plus the envelope; answers are checked against the configured cap |
| 11 minor | C22 left out `enabled` from the notices that carry a token | Taken. `installed`, `upgraded` and `enabled` carry one. Test `::token_on_enabled`; the black-box case checks the stub recorded `enabled` and not `disabled` |
| 12 minor | `read_credential`'s secret is an object, not a string | Taken. `Secret<serde_json::Map<…>>`, plus `read_credential_as::<T>()` |
| 13 minor | C3's lenient inbound parsing had no source | Taken. It is a typify override in the vendoring script, and `module/openapi.yaml` gains the sentence that a module ignores unknown members (§7) |
| 14 minor | One `rust-ci.yml` caller cannot build two images | Taken. Two caller jobs, one per image; the template is unchanged |
| 15 minor | The fixture proxy must not parse, buffer, cap or record; C9 did not say how the URL is formed | Taken. C35's proxy uses the raw `req.url`, streams, has no cap and records nothing; C9 states the mounting rule. Tests `› proxy does not record or cap the body`, `::mounted_at_the_base_path` |
| 16 minor | The publish case could not fail on the default `run` | Taken. The case asserts the started run's `chainDepth` is 1 (the action run is 0): without `run` the correlation is the request's id and the depth 0 (spec p3/09 C10, p4/05 C23). C33 says what `publish` records |
| 17 minor | C33 did not give the stub's tool rows or route permissions | Taken. C33 lists the tool and job rows (`fail` declares `Stub.Failed`), every route's auth and permission (`API_ACCESS` for `hello`, `stream`, `socket`; `CONFORMANCE_STUB__CALL` dropped) and `hook`'s `maxBodyBytes` 65536 |
| 18 minor | `token.only-to-the-api` overclaimed; the 30 s and 60 s deadlines conflicted; C34 missed a skip | Taken. The check states what the kit observes (distinct tokens per call, API paths only, none after the answer or outcome); `sse` calls get a 65 s deadline; the main version skips `version.ui` and `version.wasm-components`, and a second run checks the wasm-only version |
| 19 minor | The test map had gaps | Taken. Added `kn_module::jwks::tests::no_redirect_cap_and_deadline`, `kn_conformance::cli::tests::exit_codes`, `::version_runs_without_a_module`, `kn_module::pack::tests::startup_pack_sets_the_base_url`, `kn_module::task::tests::dropped_handle_warns`, `kn_module::routes::tests::ws_calls_have_no_platform_client` |
| 20 minor | X2's `KN_NOTIFY_MODULE_CALL_JWKS_URL` redirects trust in a production binary | Taken. X2 hands slice 15 the `KN_TLS_EXTRA_CA_FILE` pattern: a `kn/tests/compose.rs` assertion that only the gate overlay sets it, and a startup `warn` in kn-notify |

## 10. As built

Built in kelta-io/kn-sdk-rust#82 (kn-jose's async, bounded replay guard, C10), #84 (`kn-module`,
`kn-conformance`, `kn-module-stub`, released as v0.35.0: p4/11's 0.34.0 landed first),
kelta-io/kn-protocol#203 (the conformance report and fixtures schemas, the `module/openapi.yaml`
text of §7) and kelta-io/kn-dev#547 (`module-conformance.yml`, the fixture's proxy, `rust-ci.yml`'s
`image-context`, this status). Every test of §6 exists under its name.

**Departures from the text above**

- C5: `build()` returns a `Module` (`router()`, `probe_router()`, `serve(shutdown)`,
  `refresh_keys()`), not a bare `Router`: the probe listener and the native key refresh need the
  module itself. The pipeline's verify tests sit in `router::tests`, the builder's in
  `module::tests`.
- C2: `rust-ci.yml` gains `image-context` (default `.`): a workspace crate's `Dockerfile` cannot
  build with its own directory as the context. kn-sdk-rust's `images.yml` holds the two caller
  jobs (on a `v*` tag), not its `ci.yml`. The selftest builds a crate's Dockerfile with `../..`.
- C6: the packer also takes `wasm/**` (`.wasm` and `.js`), fills each `wasmComponents[].sha256`,
  and refuses a pinned path with no source and a source nothing pins; `Packed::serve` serves the
  pinned files also below `/.well-known/`, since core resolves them relative to the manifest URL.
  This is the seam p4/11's stub component uses (C34).
- C18: an `sse` handler's early answer is `Err(Box<RouteAnswer>)`, so authors meet no
  `result_large_err` lint.
- C20: a route call's cap before verification is the largest `maxBodyBytes` of the version's
  routes; the matched route's own cap is checked once the `route` claim names it.
- C24: the published event's id is UUIDv5 of `"{Idempotency-Key}\n{type}\n"` under the namespace
  `d7ba17b9-e0b9-56ef-97cd-45d2f31b724b`. A task's client has no default `Idempotency-Key`. A
  connection failure counts as transient.
- C3: platform answers a module reads are lenient like inbound bodies; typify follows neither
  cross-file `$ref`s nor `if`/`then`, so those members are `serde_json::Value`.
- C28: `run` takes `--wait-seconds <n>`: the reusable workflow starts the module and the kit
  together, and the kit retries the manifest that long.
- C26: `TestPlatform` sends a principal token on every route call, public routes included (spec
  p4/06 C14); `start_on(listener, issuer, …)` lets the kit bind `--listen` for an issuer whose host
  differs (`http://kit:9000/api/modules`); the API base is the issuer without `/api/modules`.
- C30: a version with no `baseUrl` and no `--native` skips every call check. The lifecycle checks,
  `auth.unknown-install` and `token.only-to-the-api` are skipped in native mode.
  `route.raw-body` sends every byte value 0–255 when the fixtures give no body. The `idempotent`
  and `repeat` checks count only writes made with the repeated call's own token.
- C33: `credential-type-schema.v1` needs at least one property, so `conformance-stub-hmac`'s
  schema has one optional, unused `note`; the credential the cases create stays `properties: {}`.
  The `conformance-stub.pinged` event type has a `subject`, which `event-types` requires (spec
  p4/05 C20's member list leaves it out).
- C34: the main version is a fixed `1.0.0`. The wasm-only version is served under `/wasm/` and
  has no wasm capability until p4/11 adds its component under `version-wasm/wasm/`.

**Not verified here**

- `version.ui` and `version.wasm-components` have no broken-version case: the stub ships no UI
  bundle and no component. Their rules are tested on their own (`ui::tests::u1_to_u10`,
  `wasm::tests::vectors`, kn-protocol's `wit/vectors/`).
- `action.async-completes` fails against a module that refuses every call, not yet against one that
  accepts a task and never reports an outcome.
- The stub's `ws` echo is not covered in process (`TestPlatform` over a `Router` has no upgrade);
  `route.ws-handshake` covers the handshake over TCP.
- `ci-template-selftest.yml` runs actionlint and the timeout rule on `module-conformance.yml`; a run
  of the workflow against the published stub image, and one that must fail, are left to the gate
  (spec p4/15), which runs the stub; a job calling a reusable workflow cannot expect failure.
- No gate run (spec p4/15) is implied.

