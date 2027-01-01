# P4.07 — Ports between modules, and kn-notify on module v2

> **Status:** ✅ Built 2026-11-13: kelta-io/kn-protocol#202, #214 and #217 (the contracts, the port
> settings, `package.v1`); kelta-io/kn-sdk-rust#81 (v0.32.0: `kn-jose`'s native base, the
> platform-scope credential test and system calls); kelta-io/kn-core#240, #241, #246, #249 and #250,
> released in kn-core v0.55.0; kn-notify v2.0.0, kn-identity v0.8.0 and kn-edge v0.9.2; `kn` on them
> in kn-dev (kelta-io/kn-dev#561). Not yet pinned in `distribution.yaml`. The black-box cases
> passed on a local all-in-one Phase 4 test stack built from that PR (2026-11-13): `ports.spec.ts`'
> 25, and `acceptance/automation`'s email-step (12) and retention (10) cases. §9 → As built.
> Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-12).
> Not a security slice in the README's list, but its code PRs touch security paths: kn-core
> `crates/core-modules/` (the port broker `ports`, the native transport `native` and its signing, the
> `provides` contributor), `crates/kn-core/src/edge/internal.rs` (C9's handler, which decides who is
> a system caller) and `crates/kn-core/src/vault/` (a credential test of a module-owned type); every
> kn-identity path (its mail now goes through core's broker, signed by its own key); kn-sdk-rust
> `crates/kn-jose/` (the native base, the system call); kn-dev `kn/src/serve.rs` (the native address
> `kn serve` hands core); and kn-notify's new module-call verification (`src/module_calls.rs`) and
> its port (`src/ports.rs`: the caller's tier, the secret-variable refusal), which join CLAUDE.md
> rule 10 beside its SMTP authentication. They merge on green under rule 10's Phase 4
> exception, and each PR body names the security paths it touches. The reviewer bot reads this spec
> for the broker (C6–C12), the native calls (C15–C18) and the internal token (C26). Its review and
> the dispositions are in §9.
> **Repos:** kn-protocol, kn-core, kn-notify, kn-identity, kn-sdk-rust (`kn-jose` native base
> URLs), kn-dev (`kn/`, the compose files, `acceptance/modules/`) · **Extractor session:** the
> p4/07 extractor session, 2026-11-12 · **Implementer session:** the p4/07 implementer session,
> 2026-11-12 to 2026-11-13
> **Reference:** `kelta-io/kelta` at `a80f13e`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`. Short names: `REP` =
`W/module/RemoteEntitlementProvider.java`, `REG` = `W/module/ExternalModuleRegistry.java`, `MES` =
`W/service/entitlement/ModuleEntitlementService.java`, `DOC9` =
`.claude/docs/specs/module-platform/9-external-modules.md`. Kelta Next's own earlier specs are the
other source: p2/07 (the `notify.send` port), p3/04 C15 (the module job port), p3/05 C17 (the
`smtp-login` test), p3/10 (the `notify.email` tool and the module tool port). Other slices' terms are
used as defined there: installs, their `status`, the plan, consent, contributors and `moduleWrite`
(spec p4/03); the module call client, its headers, `caller` and the principal token (spec p4/02);
admission, the breaker, counted failures and resolved settings (spec p4/04); `runtime` and the
distribution's seed (spec p4/01). The README's design calls 1, 3 and 5 apply; this spec changes
design call 3's last sentence (C26).

## 1. Scope

Inventory rows: none of its own (README row 07: "generalizes spec p3/10's port"). Its cases cover
`notify.internal-email` and `notify.email-alert-action`, whose jobs move onto the module protocol.

Today one module offers a service that others use: billing's entitlements port, which the platform
calls on its alert and watch paths. In Kelta Next, kn-notify's `notify.send` (spec p2/07) is the port every
service sends mail through, and kn-notify's flow tool, retention job and credential test reach it
through three hand-wired internal routes behind the shared `KN_INTERNAL_TOKEN`. This slice makes
both one mechanism:

- **Ports.** A module declares the ports it `provides` and the ports it `requires`. An install
  whose required port has no provider is blocked; a provider that an enabled install needs cannot be
  uninstalled. Core brokers every port call: it checks that the caller consented to the port, finds
  the tenant's one provider, and makes the signed call.
- **Native modules.** A `runtime: native` capability (spec p4/01 C7: the distribution's code) is
  called with the same signed call as an `http` one, at an address the operator configures, not
  through `kn-egress`.
- **kn-notify on v2.** kn-notify gets a manifest with its action (`kn-notify.email`, today's
  `notify.email` tool), its job (today's retention job type) and the port `kn-notify.send` (today's
  `notify.send`, now in its provider's namespace like every port, C1). Core calls
  all three, and the `smtp-login` credential test, as signed native calls. kn-notify serves no route
  that accepts `KN_INTERNAL_TOKEN`. kn-identity sends its mail through core's broker, with a call
  it signs itself (C9). kn-notify's
  migrate registers its own module version, so kn-core carries no copy of kn-notify's package.

It lifts spec p4/03 C10's `MODULE_CAPABILITY_UNSUPPORTED` blocker for `provides`, and builds spec
p4/03 C29's `MODULE_PORT_IN_USE`. It moves no gate suite: its black-box cases are
`acceptance/modules/tests/ports.spec.ts` (`forSlice('p4/07')`), which the Phase 4 gate runs (slice
15). The Phase 3 suites' email-step and retention cases keep running, with the renamed keys (§8).

### Terms

| Term | Meaning |
|---|---|
| port | A named, versioned contract of operations, `<namespace>.<name>` (C1). |
| provider | The module whose manifest `provides` a port. In a tenant: an `active` install, or a distribution version (C10). |
| requirer | A module whose manifest `requires` a port. |
| port call | One call of one operation of a port, through core (C7). |
| caller | Who asks core for a port call: an install's principal (C8) or a system module (C9). |
| native module | A distribution module whose capabilities are `runtime: native`: code of the platform, deployed by the operator (C15). |
| native address | Where core reaches a native module, from bootstrap config (C16). |
| native base | `kn-native://<module id>`: the base URL a native call is signed for (C15). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A module declares a service it provides to the platform; the platform uses it only while the install can be called. | `REG:53-56`, `:391`; `DOC9` §3.6 |
| R2 | A call to a provided service is a signed module call with a deadline, and names the user it acts for when there is one. This slice keeps the signed call and the deadline; the user it acts for exists only on the platform's own calls, which slice 13 builds (X3). | `REP:64-70` (2 s); `REG:294`; `AlertDispatchService.java:216`, `WatchController.java:215`, `:399` |
| R3 | A provider that is not installed or cannot be called is "unavailable": the caller gets a distinct failure and decides what it means. | `REP:50-52`; `MES` (the restrictive fallback) |
| R4 | A service sends one templated mail in a tenant through `notify.send` (`kn-notify.send` here, C22); a repeated idempotency key answers the first message and sends nothing. | spec p2/07 → The `notify.send` port, C13 |
| R5 | kn-identity's invites, admin resets, password-changed and account-locked mail go through `notify.send` (`kn-notify.send` here). | spec p2/17; kn-identity `delivery/notify.rs` |
| R6 | A flow step sends a template to one recipient once per visit; the mail is logged with the run, its actor and its record (spec p3/10 C1–C14, unchanged). | spec p3/10 |
| R7 | The email log's retention runs as a scheduled job type owned by kn-notify. | spec p3/04 C14, C15 |
| R8 | An `smtp-login` platform credential is tested against the relay by kn-notify. | spec p3/05 C17 |
| R9 | A system sender may send a template that holds a secret variable (a claim or reset link it minted); a flow may not. | spec p3/10 C7 |

## 3. Deliberate changes

### Ports in the manifest and the plan

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The shapes, checked at fetch** (spec p4/01 Annex A, amended). `provides[]`: `{port, version ≥ 1, description? (≤ 500 characters, shown in a requirer's consent), operations: [{op, runtime?: http \| native, timeoutMs? 1–30000, default 10000}] (1–50)}`. `op` matches `^[a-z][a-z0-9-]{0,62}$` and is unique within its entry. `requires[]`: `{port, version ≥ 1, optional? (default false)}`. A port name matches `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$` (at least two segments). New rules, each `422 INVALID_MANIFEST` at its pointer: a `provides` port's first segment is the module's own `id` (`portNamespace` at `/provides/<n>/port`), with no exception, the distribution's seed included (`kn-notify.send`); a port appears at most once in `provides` and once in `requires` (`unique`); a module does not require a port it provides (`portSelf` at `/requires/<n>/port`); an `http` operation needs `baseUrl` (`baseUrlRequired`, as spec p4/01 C7). A port version is additive: a provider of version `M` serves calls of every version up to `M`, and a contract that drops an operation is a new port name. A tenant module's `id` never starts `kn-` (spec p4/01 C7), so no tenant module can provide a distribution module's port. | yes | Spec p4/01 C3 validated only the base fields. The namespace makes the provider of a port unique by construction (C4). p2/07's `notify.send` had no namespace: a tenant module named `notify` could have provided it |
| C2 | **The `provides` contributor** (spec p4/03 C10) lifts `MODULE_CAPABILITY_UNSUPPORTED` at `/provides`. Its plan hook lists each provided port in the consent: `{kind: "port", port, version, operations: [op…], runtime}` (`tenant-module-plan.v1`'s `capability.kind` gains `port`). Its apply hook writes nothing: the broker reads the installed version's manifest per call (C10), so no port table exists and nothing is cached (rule 3). Spec p4/03 C25's widening already lists a new provided operation. | yes | README design call 5: the install is the registration. The reference registered a provider object per pod and dropped it on refresh (`REG:391`) |
| C3 | **Required ports at plan and enable** (spec p4/03 C12, as built, made precise). A required port is met by a provider of that port at the required version or later: the non-withdrawn distribution version that provides it when the port's module has any distribution version (`kn-notify.send` from kn-notify), else an enabled install of the tenant whose installed version provides it (amended by spec p4/13 C8: a seed module's port is never met by an install, and a registered `kn-` module's port is met by its install). The consent's `requires` entry is `{port, version, optional, provider, description}`: `provider` the providing module's id or `null`, `description` the provider's. The blocker and warning stay `PORT_UNAVAILABLE` at `/requires/<n>`. Enable (spec p4/03 C23) reruns the check. | yes | README row 07 ("install blocks on an unmet required port"); the admin sees which module will serve the port before consenting |
| C4 | **One provider per port by construction.** Every port is named in its provider's namespace (C1). A distribution module is never a tenant install (spec p4/01 C4, p4/03 C2), and a tenant holds one install per module id, so a tenant has at most one provider of any port. `PORT_CONFLICT` (spec p4/03 X5) is not built: it cannot occur. | no | The simplest rule that leaves no choice to make at call time. A second provider of one contract (another mail provider) is one slice when one exists (§5 D2) |
| C5 | **`MODULE_PORT_IN_USE`** (spec p4/03 C29, built here). The uninstall plan of a provider is blocked while an enabled install of the tenant requires one of its ports without `optional`; the upgrade plan of a provider is blocked when the new version drops such a port or provides it at a version below a dependant's. `meta.dependants` lists `{tenantModule, moduleId, port, version}`. Disabling a provider is not refused: it is the kill switch, and its dependants' calls then fail `PORT_PROVIDER_UNAVAILABLE` (C10). | yes | A dependant must never be left consented to a port nothing serves without the admin choosing it |

### The broker

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **A module reaches another module only through a port, and a port only through core.** There is no direct module-to-module address: a requirer never learns its provider's base URL, and a provider is called only with core's assertion. Every port call runs `core_modules::ports::call(tenant, caller, port, op, input, options)`, the one function the public route (C8) and the internal route (C9) call. **Bodies are sensitive** (rule 5): a port call's `input`, `output` and the provider's `error.cause` carry claim and reset links (`x-kn-secret` variables) and the caller's data, so core and every provider hold them in a wrapper with no `Debug`, `Display` or `Serialize` of its own (`kn_service::Sensitive<Bytes>`) from parse to send. They are never logged, put in a span attribute or a metric, or echoed in an error detail at any level; a refusal or failure logs the port, op, caller kind, reason and status only. | no | README row 07 ("core brokers a port call to its provider"); one place checks consent, finds the provider and signs |
| C7 | **What a port call carries to the provider.** Core sends `POST {base}/ports/{port}/{op}` with spec p4/02 C11's client and `CallKind::Provides` (kn-core `crates/core-modules/src/call.rs`): the assertion, `Content-Type: application/json`, `traceparent`, `Idempotency-Key` = the call's `callId`, and for an `http` provider `Kn-Access-Token` = **the provider install's own** principal token (spec p4/02 C11 lists `provides` operations), never the caller's (D1). The body (`schemas/modules/port-call.v1`, Annex B): `callId`, `port`, `version` (the caller's required version), `op`, `input`, `caller` and `timeoutMs`. `caller` is `{module, tier, tenantModule}`: the calling module's id, its tier and its install id (`null` for a system module). For a caller that is an install's principal, the assertion's `caller` claim is `{sub: <the principal's user id>, user_type: "SERVICE", source: "port"}`; a system caller's call has `{sub: <the system module's id>, user_type: "SYSTEM", source: "port"}` (spec p4/02 C8's `caller` gains the source `port` and the user type `SYSTEM`). The tenant is the assertion's `tenant_id`, never repeated in the body. | yes (module authors) | R2. The provider learns who called from signed bytes, and acts with its own grants only |
| C8 | **The public route: `POST /{slug}/api/port-calls`** (JSON:API, a dedicated route beside the module routes of `crates/core-modules/src/api.rs`, rule 7; `openapi/core/port-calls.yaml`), as an install's principal. Attributes: `port`, `op`, `input` (an object), optional `idempotencyKey` (`^[A-Za-z0-9_.:-]{1,200}$`) and optional `timeoutMs` (100–30000). Checks, in order, before any call: (1) the caller is the `SERVICE` principal of an install (`amr` `service`), else `403 FORBIDDEN`; (2) the install is `active`, else `409 MODULE_NOT_ACTIVE`; (3) the body: a missing or ill-typed member is `400` at its pointer, `input` over `modules.ports.max-payload-bytes` is `400 maxBytes`; (4) `port` is in the `requires` of the install's last apply (the consent, never the manifest alone), else `403 PORT_NOT_DECLARED` with `meta.port`; (5) the caller's rate, `modules.ports.max-calls-per-minute` per install, else `429 RATE_LIMIT_EXCEEDED` with `Retry-After`; (6) the provider (C10). The answer is `201` (no `Location`, not stored, `Cache-Control: no-store`) of type `port-calls`, `id` the `callId`, with attributes `port`, `op`, `version`, `provider` (the module id), `outcome` (`output` or `error`), `output` (an object or `null`), `error` (`{name, cause?}` or `null`) and `durationMs`. A refusal is counted and logged with its reason, never the input. | yes | Rule 2: a created call, as spec p4/04's credential reads and health checks. The module reaches core with the token every call already gave it (design call 3) |
| C9 | **The internal route for system modules: `POST /internal/port-calls`** on core's internal listener (`KN_INTERNAL_TOKEN` opens the listener; plain JSON, `openapi/internal/modules.yaml`). The token only reaches the route: **the caller and the tenant come from a signed system call, never from the body.** The request carries `Kn-System-Call: <kn-system-call+jwt>`, signed by the system module with a key of the identity JWKS core already trusts for access tokens (`GET /internal/jwks`; only kn-identity holds that ring, and its holder could already mint any access token, so the call adds no trust). Claims: `iss` the identity issuer, `aud` `{core internal base}/internal/port-calls`, `sub` the module id, `tenant_id`, `body_sha256` (base64url SHA-256 of the exact body), `jti` (a UUID, single use within its lifetime, held in a TTL map), `iat`, `exp` (at most 60 s after `iat`, 30 s skew); header `typ` `kn-system-call+jwt`, `alg` the ring's. Body: `port`, `op`, `input`, optional `idempotencyKey` and `timeoutMs`, as in C8; `module` and `tenantId` are refused members (`400`). Checks: the token (`401`, no body); the assertion (`401`, no body: a bad signature, `typ`, `aud`, digest, expiry or a replayed `jti`); the body (`400`); `sub` is a `system`-tier distribution module whose seeded manifest `requires` the port, else `403 PORT_NOT_DECLARED`; `tenant_id` names an `ACTIVE` tenant, else `404 TENANT_NOT_FOUND`; then the provider (C10). The answer is `200` with C8's attributes as a plain object. No rate limit: a system module is the platform's own code. kn-sdk-rust `kn-jose` builds and checks the call (`system_call`), with kn-protocol vectors. | no | R5. The edge and kn-notify still hold `KN_INTERNAL_TOKEN` (C26), so the token alone must not name a sender: with it, a body `module` could send as kn-identity in any tenant |
| C10 | **The provider, found per call** in one short `TenantTx` (`modules` read): the module named by the port's namespace: when the module has a non-withdrawn distribution (seed) version, only that version, never an install (amended by spec p4/13 C8: the test was "its id starts `kn-`", which a registered `kn-` module such as kn-billing also matches); otherwise only the tenant's install of it whose installed version provides the port. Refusals are `503 PORT_PROVIDER_UNAVAILABLE` with `meta.reason`: `no-provider` (none, or the provider's version is below the caller's, after an optional port's provider left), `not-active` (the provider install is not `active`), `degraded` (its breaker is open, with `Retry-After` from `retry_at`), `not-deployed` (a native provider without an address, C17). `op` must be one of the provider's operations for the port, else `422 PORT_OPERATION_UNKNOWN` with `meta.op`. An `http` provider passes spec p4/04 C27's admission and its breaker counts the call per spec p4/04 C29; a native provider passes C17's. Nothing is cached between calls, so a disable or an upgrade on one replica holds for the next call on every replica. A provider is never searched in another tenant. | yes | R1, R3; rule 3 without a registry |
| C11 | **Idempotency.** With `idempotencyKey`, the `callId` is a UUIDv5, in the namespace `5fe5ef97-380a-4c88-8200-b3f11752057a` (kn-protocol `schemas/modules/port-call.v1`'s `x-kn-call-id-namespace`, with vectors), of `<tenantId>`, the caller (`tenant-module:<install id>` or `module:<system module id>`), `port`, `op` and the key, each followed by a newline, so a repeated call reaches the provider with the same `Idempotency-Key` and two callers' equal keys never meet. Without it, `callId` is a new UUIDv7. A provider treats a repeated `Idempotency-Key` as the same call (spec p4/04 Annex A). Core never repeats a port call by itself: the caller retries. | yes | R4: identity's delivery-intent keys (one UUID per intent) keep their effect through the broker |
| C12 | **The provider's answer.** `200` with exactly `{"output": <object>}` or `{"error": {"name", "cause"?}}` (`name` matches `^[A-Z][A-Za-z0-9]*(\.[A-Z][A-Za-z0-9]*)+$` and does not start `States.`, `Flow.`, `Port.` or `Module.`; `cause` at most 1000 characters), at most `modules.ports.max-payload-bytes`, is the call's `outcome`. Core maps the rest: its deadline passed → `504 PORT_TIMEOUT`; a connection or TLS failure, a blocked destination, `502`, `503`, `504` or no principal token → `503 PORT_PROVIDER_UNAVAILABLE` (`meta.reason: unreachable`); any other status, a body of neither shape or over the cap → `502 PORT_ANSWER_INVALID` with `meta.status` or `meta.reason`. The deadline is the least of the operation's `timeoutMs` and the caller's `timeoutMs`, sent as `timeoutMs` and enforced by `kn_egress::Limits` (`connect` = `modules.calls.connect-timeout-ms`) or C15's transport, and an outer timer (rule 8). Core does not check `input` or `output` against a schema: the port's contract is between its provider and its requirers (D3). | yes | R3. A provider's business error is a result its caller handles; a transport failure is the broker's |
| C13 | **Settings** (core's package, platform scope, guard settings): `modules.ports.max-calls-per-minute` (1–60000, default 600), `modules.ports.max-payload-bytes` (1024–4194304, default 262144; input and output each). Metrics: `kn_module_port_calls_total{caller_kind,outcome}` (`caller_kind` `install` or `system`; no module, port or tenant label) and `kn_module_call_duration_seconds{kind="port"}`. A port call writes no audit row: its effect is the provider's to record (the email log, D4). | yes (operators) | Rule 1 |

### Native modules

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **`runtime: native` is dispatched.** Spec p4/04 C9 stored and ignored it. An action, a job, a port operation (and a credential test, C23) whose runtime is `native` is a signed call to the module's native address (C16). Everything above the transport is spec p4/04's and this spec's: the tool row and the flow engine (spec p4/04 C1–C6), the job engine (C17 there), the broker (C10). | yes | One protocol for every module: kn-notify runs the same calls a tenant module does, and `kn-conformance` can check it (README → gate) |
| C15 | **The native call** (kn-core `core_modules::native`). The request goes to `{native address}/{path}` over HTTP or HTTPS on the operator's network: not through `kn-egress`, which guards tenant-chosen destinations; with no redirect, `modules.calls.connect-timeout-ms`, the call's deadline and the caps of the call kind. It is signed with the `module-call` ring by spec p4/02 C8's claims with three changes: `aud` is the native base `kn-native://<id>`; `htu` is the native base followed by the path below the native address and the query, exactly as sent (spec p4/02 C9's rules for the path below the base); `sub` is the module id. It carries no `Kn-Access-Token` and so no `ath`: a native module has no install and no principal, and reads what it needs from core itself (C26). The native base is not an `https` URL, so a native assertion can never pass an `http` module's `aud` check, and no `http` module's assertion passes a native one. **One platform-scope call exists:** a credential test (C23) of a `platform`-scope type has no tenant, so its assertion has no `tenant_id` or `tenant_slug` and carries `scope: "platform"`. A native module accepts such a call only on `POST /credential-tests/{type}` and refuses `scope` on every other path (spec p4/02 C8 and M13, amended; kn-protocol vectors for both). Rule 4 holds: there is no sentinel tenant, and the call reaches no tenant data. `kn-jose`'s `call` and `verify` accept a `kn-native` base (kn-sdk-rust; vectors in kn-protocol). | yes (module authors) | Spec p4/01 C7: native code is linked into the distribution and deployed by the operator; its address is not the internet's, and the loopback of `kn serve` is one `kn-egress` refuses by design (spec p4/02 C11) |
| C16 | **The native address is bootstrap config.** kn-core reads `KN_NATIVE_MODULE_URLS`: comma-separated `<module id>=<url>` (an absolute `http` or `https` URL with no userinfo, query or fragment, stored without a trailing `/`; each id once). A bad value refuses startup (`78`). An id that no non-withdrawn distribution version declares a native capability for is warned once, at the startup task `module registry seed`. It replaces kn-core's `KN_NOTIFY_INTERNAL_URL` (spec p3/04 C15, p3/05 C17): no kn-core code names a module. `kn serve` hands core one entry per native module it composes (`kn-notify=http://127.0.0.1:<loopback>/modules/kn-notify`) and refuses an explicit value (`78`), as for the other loopback addresses. The split stack sets `kn-notify=http://kn-notify:8081/modules/kn-notify` on both `kn-core` replicas (`compose/overlays/split.p4.yaml`). Compose's merge cannot remove one key, so `compose/overlays/split.p4.yaml` restates `kn-core`'s and `kn-identity`'s `environment` with `!override`, without `KN_NOTIFY_INTERNAL_URL`, and `kn/tests/compose.rs` asserts that the Phase 4 split stack sets it on no service. | yes (operators) | Rule 6: an address is a deploy fact, not a runtime setting. Rule 0: no module-specific variable in core |
| C17 | **Native admission.** A native call is admitted when the tenant is `ACTIVE`, a non-withdrawn distribution version of the module declares the capability, and its native address is configured in this process; else the action raises `Module.Unavailable` (`cause`: `not deployed`), the job run is transient (`MODULE_UNAVAILABLE`, spec p4/04 C18) and the port call is `503 PORT_PROVIDER_UNAVAILABLE` (`not-deployed`). A native module has no install, no breaker and no health probe: its availability is its process's readiness, which the operator watches. A transport failure maps as for an `http` module (spec p4/04 C5, C17; C12). A native call carries `settings: {}`: a native module reads its own settings (C26). | yes | A platform-tier module is platform-scoped and never a tenant install (spec p4/01 C4, p4/03 C2), so spec p4/04's per-install health rows do not apply |
| C18 | **A native module verifies every call.** It runs spec p4/02 M1–M12 with `kn-jose`'s `verify`, its native base as the audience, and `iss` = `{platform.public-base-url}/api/modules` (the setting it reads). It takes core's keys from **`GET /internal/modules/module-call-jwks`** (core's internal listener, `KN_INTERNAL_TOKEN`; the `module-call` ring's `next`, `current` and `previous`, as spec p4/02 C20 (4)'s `principal-grant-jwks`), with a deadline, a 64 KiB cap, a refetch in its `ConfigChanged` handler for `module-signing-keys` that drops a `kid` no longer listed (rule 3), and on an unknown `kid` at most once per 10 s, single-flight (M3). M13 becomes: `sub` is the module's id, and `tenant_id` names an `ACTIVE` tenant, or the call is C15's platform-scope credential test. A refused call is `401` with no body, or `503` while a `kid` is unknown and the last fetch failed. | yes (module authors) | The public JWKS sits behind the edge, which a split service does not call; the internal route is the one identity already uses for the other ring |

### kn-notify on v2

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **kn-notify's manifest** (kn-protocol `modules/kn-notify/kn-module.json`, version `2.0.0`; Annex A): `tier: platform`, no `baseUrl`, `actions: [{key: "email", runtime: "native", timeoutMs: 30000}]`, `jobs: [{key: "email-log.retention", runtime: "native", timeoutMs: 600000}]`, `provides: [{port: "kn-notify.send", version: 1, description, operations: [{op: "send", runtime: "native", timeoutMs: 10000}]}]`. Spec p4/01 Annex A's `jobs[].timeoutMs` bound becomes 1–120000 for `http` and 1–3600000 for `native`: a native job runs in the platform's own process, and retention runs up to 600 s today (spec p3/04). kn-identity's manifest (`1.1.0`) gains `requires: [{port: "kn-notify.send", version: 1, optional: true}]`: identity runs without kn-notify, as today, and its mail is then unavailable. | yes | README row 07 ("kn-notify gets a manifest"). The port is renamed into its provider's namespace (C1) |
| C20 | **The action `kn-notify.email`.** The package's `records/flow-tools.json` row becomes key `kn-notify.email`, `kind: module`, `owner: module:kn-notify`, with spec p3/10 C1's schemas, category and widgets; `errors` `Notify.UnknownTemplate`, `Notify.Invalid`, `Notify.LimitExceeded` (spec p4/04 C5 lists `Module.Unavailable` and `Module.Forbidden` implicitly); `retry` `[{errorEquals: ["Module.Unavailable", "States.Timeout"], maxRetries: 2}]`; `timeoutSeconds` 10, `maxTimeoutSeconds` 30. The key follows spec p4/04 C1's one rule (`<moduleId>.<key>`), so `notify.email` goes (no tenant runs Kelta Next yet; Phase 7's converter writes `kn-notify.email`). The call is spec p4/04 C4's `POST /actions/email` (`action-call.v1`), which gains **`visitId`**: spec p3/10 C3's call id, the same for every attempt of one visit of the state. kn-notify's send takes `flow:<visitId>` as its idempotency key, so a retry after a lost answer still mails once (R6), and `callId` keeps its per-attempt meaning. `sentBy` is the assertion's `caller.sub` (the run's identity), and `tenantId` and `actor` leave the body. Every other rule of spec p3/10 holds unchanged (the cap, the record, the log's `flowRun`, no `SEND_EMAIL`). | yes | README row 07; spec p4/04 X3. Spec p4/04 C4 made the call id per attempt, which alone would mail twice on a retried timeout |
| C21 | **The job `kn-notify.email-log.retention`.** The `job-types` row becomes key `kn-notify.email-log.retention` (`owner: module:kn-notify`, `timeoutSeconds` 600, the rest as spec p3/04 C14), and the seeded `scheduled-jobs` row `email-log-retention` names it. Core's job engine calls spec p4/04 C17's `POST /jobs/email-log.retention` (`job-call.v1`, `Idempotency-Key` the run id) as a native call. The answer and its mapping are spec p4/04 C17's; the output is spec p3/04's retention output. | yes | Spec p4/04 X3 |
| C22 | **The port `kn-notify.send` v1** (kn-protocol `schemas/ports/kn-notify.send.v1.schema.json`, replacing `schemas/internal/notify-send.v1`; spec p2/07's `notify.send`). Operation `send`: input `{to, templateKey, locale?, variables?, record?}` (closed; spec p2/07's checks for each member), output `{id, status, locale, replayed}`, errors `Notify.UnknownTemplate`, `Notify.Invalid` (`cause` the constraint codes at their pointers, never a value), `Notify.LimitExceeded`. `tenantId`, `source` and `idempotencyKey` leave the input: the tenant is the assertion's, the source is the caller's, and the idempotency key is the call's (C11). kn-notify records the message with: `source` the caller's module id when its tier is `system` (`kn-identity`, as today), else `module` with the new attribute `module` (the calling module's id; `email-messages` gains it and `filter[module]`); `sentBy` the assertion's `caller.sub` or `null`; dedupe on (tenant, `Idempotency-Key`). Two rules for a caller that is not `system`: a template with a secret variable in any variant it reads is refused (`Notify.Invalid`, `cause` `secretVariable at /templateKey`), as spec p3/10 C7 refuses it for a flow; and the tenant's module mail created in the last hour, from every non-`system` caller together, counts toward **`notify.modules.max-sends-per-hour`** (kn-notify's package; integer 0–100000, default 1000, scopes and narrowing as spec p3/10 C13's flow cap), past which the call answers `Notify.LimitExceeded` with `cause` the seconds until the oldest counted send leaves the hour; a replay is not counted. No `SEND_EMAIL` is checked: the admin's consent to the module's `requires` is the grant, and the consent shows the port's `description`. | yes | R4, R9. The source can no longer be chosen by the caller: today any holder of the token could send as `kn-identity`. A module's mail is capped as flow mail is (spec p3/10 C13) |
| C23 | **A module-owned credential type is tested by its owner when the owner is native.** `credential-types` rows owned by `module:<id>` with `testable: true` are allowed for a distribution module whose manifest declares a native capability; core's credential test (spec p3/05 C17) of such a type sends `POST {native address}/credential-tests/{type}` as a native call (platform-scope for a `platform` type, C15), body `schemas/modules/credential-test-call.v1` (spec p3/05's request: `credentialType`, `properties`, `secret`, `timeoutMs`), answer spec p3/05's `{status, code, durationMs}`, with `Cache-Control: no-store`, the body never logged on either side. `smtp-login` (owner `module:kn-notify`) is the one such type. A tenant module's type stays `testable: false` (spec p4/04 C22): it would receive an opened secret. | yes (operators: same answers) | R8. The vault opens the secret as before; only the transport to its owner changes |
| C24 | **kn-notify serves the module protocol, and nothing that takes the token.** On its internal listener (split: port 8081; `kn serve`: the shared loopback), under `/modules/kn-notify`: `GET /health` (spec p4/04 C30's answer), `POST /actions/email`, `POST /jobs/email-log.retention`, `POST /ports/kn-notify.send/send`, `POST /credential-tests/smtp-login`, each behind C18's verification first (a refused call reads no body). `POST /internal/notify/send`, `POST /internal/flow-tools/calls`, `POST /internal/jobs/runs` and `POST /internal/notify/credential-tests` go, and with them kn-notify's check of `KN_INTERNAL_TOKEN` on any inbound call. Its public routes through the edge (`/api/notify/**`, `Kn-Assertion`) are unchanged. | no | README row 07 ("its internal calls move from `KN_INTERNAL_TOKEN` to signed calls"). The edge holds the token and faces the internet; it can no longer send mail through kn-notify |
| C25 | **kn-identity sends through core's broker.** Its delivery client calls `POST {core}/internal/port-calls` (C9) with its own `Kn-System-Call`, `port: "kn-notify.send"`, `op: "send"`, the input, its existing idempotency key (the delivery intent's UUID, `FrozenRequest::freeze`) and its deadline. The frozen, sealed request (`delivery/crypto.rs`) becomes envelope version 2: the C9 body's bytes (`port`, `op`, `input`, `idempotencyKey`), with the tenant and the intent bound by the envelope as today; `tenantId` and `source` leave the frozen bytes, and `validate` checks the port and op instead of `source`. A pending version-1 row (sealed before the upgrade, `0003_claim_delivery.sql`) is opened and mapped once at send: its `source` must be `kn-identity` and its `tenantId` the row's tenant, and the rest become the version-2 body; no migration rewrites rows. The answer mapping keeps today's rule: only `outcome: output` (a queued or replayed message) confirms the intent; every other answer, an `error` outcome included, is retryable under the existing backoff, so a template an admin fixes is sent by a later attempt. kn-identity's `KN_NOTIFY_INTERNAL_URL` goes (a set value exits `78` as any undeclared `KN_*` name). | no | R5; one route to every provider. kn-identity no longer needs kn-notify's address, and no one else can send as it |
| C26 | **The internal token after this slice.** `KN_INTERNAL_TOKEN` is accepted only by the system modules' internal routes: core's, kn-identity's and the edge's `/internal/**`; on core's `POST /internal/port-calls` it names no caller (C9). kn-notify accepts it on none (C24); it still presents it to core to read its settings layers, tenants, principals, template variants, its `notify.smtp` vault read and the module-call JWKS (C18), and, from spec p5/13 C24, to look up and upsert records of the collections core's package marks `nativeWrite` for it. README design call 3's last sentence becomes: "`KN_INTERNAL_TOKEN` is accepted only by system modules (slice 07 moves every call into kn-notify off it)." | no | kn-notify connects as `kn_app` and holds the field-key ring, so an outbound credential of its own would protect nothing while it holds those (D6). What changes is who can call it |

### kn-notify's package comes from kn-notify

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **kn-notify registers its own version** (spec p4/01 B1, decided here). kn-protocol's `modules/kn-notify/` stays the source (rule 9). kn-notify vendors `kn-module.json` and `kn-package.json` from it (`scripts/vendor-package.sh`, byte-equal, in place of its `package/` copy) and embeds them. Its migrate gains the step `seed-notify-module` after `provision-notify-stream` (in `kn migrate` and in `kn-notify migrate`), which calls **`core_modules::seed::register`**: the one function core's own `seed-module-registry` step now calls per module, holding spec p4/01 C22's checks, the `module_version` upsert (`origin: distribution`), the platform content (setting definitions, edge routes and route policies, platform records) and their config events through core's outbox, in one `PlatformTx`. A seeder withdraws only distribution versions of the module ids it seeds: core's step those of its own index, kn-notify's step kn-notify's (so `1.0.0`, which an earlier core seeded, is withdrawn by kn-notify's `2.0.0`). kn-notify's serve waits for its own version with equal digests (startup task `module registry seed`, naming `kn-notify migrate`). kn-core drops `metadata/modules/kn-notify/` and its index entry, and no kn-core source names kn-notify. **Seeders run one at a time in a database** (amended 2027-01-01): the migrate Jobs of several services may start together, and each seeder holds one advisory lock from its read of the distribution set (C28) through its install of that set and its withdrawals; the others wait for it without a limit, as `migrate` does for its own lock. The lock is a transaction's, on a connection outside the seeder's pool, so it holds through PgBouncer in transaction mode and with `DATABASE_POOL_MAX=1`. A seeder that loses it fails, and its rerun finishes. Core's own migrate still runs before the other seeders. | yes (the registry rows) | README row 07 ("no vendored copy in kn-core"). A module's package changes with the module's release, not with core's |
| C28 | **Core reads distribution content from the registry, not from its binary.** Every reader that took kn-notify's package from the compiled seed (`wiring`'s metadata packages, the vault's credential types, `edge.rs`'s routes, the settings definitions and schema counts) reads the non-withdrawn distribution versions in the registry: loaded at startup through one labelled platform read (`distribution-modules-read`) and reloaded in a `ConfigChanged` handler for `module-versions` (rule 3). The compiled seed covers core's own index (kn-edge, kn-identity, kn-shell) and is read the same way once migrate wrote it. A seeder reads the same set under C27's lock, so once every seeder has finished, in any order, `package_state` holds the package hash that serve computes from the registry. `message-templates`' collection definition moves from kn-notify's package to core's (`packages/core/collections/message-templates.json`): core stores the collection, serves its routes and checks it on a flow save (spec p3/10 C8). The packaged templates (`records/message-templates.json`), `SEND_EMAIL`, `VIEW_EMAIL_LOG` and their grant rows stay kn-notify's. | no | A package that is data in the registry is read where the data is, so a notify release needs no core release (D7 if the reload proves too wide) |
| C29 | **`message-templates` gets `moduleWrite: user`** (spec p4/04 C22, which left it here): a tenant module may ship templates, written as the consenting admin with provenance, so the tenant may edit them and an upgrade keeps those edits. A packaged template's `key` starts with the module id, `-` written `_`, and a dot (`acc_example.welcome`), else the blocker `MODULE_TEMPLATE_KEY_NOT_OWN` (`meta.file`, `meta.key`). | yes | A module that requires `kn-notify.send` ships the templates it sends |
| C30 | **What goes.** kn-core: `core_flow_runs::Ports`, `core_jobs::module_port::ModulePort`, `NOTIFY_MODULE`, the `port` tool kind (`AVAILABLE_TOOL_KINDS` and `flow-tools.v1` lose it; a stored `kind: port` row is refused by the schema) and the error name `Port.Unavailable`. The tool key `notify.email` and spec p2/07's port name `notify.send` (C1). kn-protocol: `schemas/internal/flow-tool-call.v1`, `job-run.v1`, `notify-send.v1`, `notify-credential-test.v1` and their paths in `openapi/internal/notify.yaml` (which keeps core's template read). | yes (the kind and the error name) | Spec p4/04 X3: one dispatch per capability |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `services[]`, `/kelta/v1/services/{port}/resolve` | C1, C7: `provides[]` and `/ports/{port}/{op}`; Guiding rule 1 | `REP:9`, `:64` |
| A per-pod provider object registered on refresh | C2, C10: the installed version's manifest, read per call | `REG:391` |
| `cacheTtlSeconds`, the answer cache per pod | a caller that needs a cache keeps its own; slice 13 decides for entitlements | `REP:12-17`, `:80-95` |
| The restrictive fallback inside the platform | the caller maps `PORT_PROVIDER_UNAVAILABLE` itself; a port is a contract, not a policy | `MES` |
| Two providers of one port in a tenant, `PORT_CONFLICT` | C4: one provider by construction (D2) | spec p4/03 X5 |
| `notify.send`'s caller-chosen `source`, and a sender named by the body | C9, C22: the signed caller's module id | spec p2/07 |
| The platform calling a port for a user (entitlements on the alert and watch paths) | slice 13 builds the `platform` caller and its `onBehalfOf` (X3) | `AlertDispatchService.java:216`, `WatchController.java:215` |
| A per-call audit row | C13: the provider records the effect (D4) | — |

Reference bugs fixed here, each a behavior change for the parity report: none in the reference's
port; Kelta Next's own changes are the source of a send (C22), one send per visit through the new
per-attempt call id (C20), and the mail of a tenant module capped (C22).

## 5. Open questions

None for Craig: no product decision is open. Design notes the implementer may revisit, with the
reason in this spec:

- **D1. The provider acts with its own token.** "As the caller's principal" (README row 07) is the
  authorization: the call is admitted by the caller's consent and the provider learns the caller's
  principal from the signed `caller` claim. Handing the provider the caller's token would give the
  provider every grant of the caller, which no admin consented to.
- **D2. Namespaced ports.** A port's first segment is its provider, so a tenant cannot hold two
  providers of one port and the broker never chooses. If a second implementation of one contract
  appears (another mail provider), an `implements: [<port>]` list on `provides` and a per-tenant
  choice are one slice; the call shape does not change.
- **D3. Core brokers bytes, not schemas.** Core checks the envelope, the size and the deadline; the
  contract's schemas are kn-protocol's for distribution ports (`schemas/ports/`) and the provider's
  documentation otherwise. A port schema registry is one slice when two independent parties need it.
- **D4. No audit row per call.** A port call is as frequent as the provider's work. The provider
  records its effect (a message in the email log, with `source`, `module` and `sentBy`); refusals
  are counted and logged.
- **D5. A native module has no breaker.** It has no install to hang a health row on, and it is the
  platform's own process; its readiness and the operator's alerts cover it.
- **D6. kn-notify keeps the token for its reads.** While kn-notify connects as `kn_app` and holds
  the field-key ring, a separate outbound credential protects nothing. When a distribution module
  runs with its own database role (not in Phase 4), its reads move to a credential of its own.
- **D7. Reloading distribution content.** If reloading the metadata registry in a `ConfigChanged`
  handler proves too wide (C28), the fallback keeps the same source: core reads the registry's
  distribution versions at startup only, both topologies run kn-notify's migrate before core serves
  (`kn migrate` already does; the split stack adds `kn-notify-migrate` to `kn-core`'s `depends_on` in
  `compose/overlays/split.p4.yaml`, and a Kubernetes install orders its Jobs the same way), and a kn-notify package change needs core's replicas
  restarted, which the runbook says. Record the choice in §9.

Hand-offs to other slices:

- **X1. Slice 09** shows each install's provided and required ports, their providers and
  dependants, on the module detail view, and the distribution's modules with theirs.
- **X2. Slice 10** gives `kn-module` a typed handler for `/ports/{port}/{op}` and a client for
  `POST /api/port-calls`; `kn-conformance` adds: a port operation answers `output` or `error` only, a
  repeated `Idempotency-Key` has no second effect, and a call failing M1–M12 gets `401`, against an
  `http` base or a native one (`kn-native://kn-notify`, which the gate runs, slice 15).
- **X3. Slice 13** (closed by spec p4/13 C9: core reads `user-entitlements` and never calls the port, so no platform caller is built) was to build the platform's own port calls: a `platform` caller kind whose `requires` are
  declared in core's package (data, not code); an optional `onBehalfOf` user, which core sets from the
  authenticated request and which the body and the `caller` claim carry (R2); and the choice of the
  provider whose port a platform contract uses, by data (D2's `implements` plus a setting), so no
  core code names `kn-billing.entitlements` (rules 0, 1; C16).
- **X4. Slice 15**: the gate stacks carry C16's variables (`compose/overlays/split.p4.yaml`).
- **X5. Phase 7** (`kn-migrate-from-kelta`): an `EMAIL_ALERT` step becomes a `kn-notify.email` task
  (spec p3/10 C4).

## 6. Test map

Black-box: `acceptance/modules/tests/ports.spec.ts` (kn-dev, `forSlice('p4/07')`). Each port case
installs fixture modules by URL, so it also needs slices 01–04. The notify cases read the email log
(`/api/notify/email-messages`) and make their own templates.

| Rule | Case |
|---|---|
| C1, C4 | `a port outside the module's namespace is refused at fetch` (a tenant module's `kn-notify.send` too) |
| C1 | `a module that requires a port it provides is refused at fetch` |
| C2 | `a provider's plan lists its ports, and it installs` |
| C3 | `a required port is met by an active provider at the version or later` |
| C3, C19 | `kn-notify.send is met by the distribution's kn-notify` |
| C5 | `a provider that an enabled install requires cannot be uninstalled` |
| C5 | `an upgrade that drops a port an install requires, or lowers its version, is refused` |
| R1, R2, C6–C8, C11, C12 | `a module calls another module's port through core, signed, with its own token` |
| R3, C12 | `a provider's named error is the call's error outcome` |
| C8 | `a port the caller did not require is 403 PORT_NOT_DECLARED` |
| C8 | `a user's token cannot call a port` |
| C8 | `a malformed port call is 400 at its pointer` |
| C10 | `an operation the provider does not offer is 422 PORT_OPERATION_UNKNOWN` |
| R1, R3, C5, C10 | `a disabled provider is PORT_PROVIDER_UNAVAILABLE and is not called` |
| C12 | `a slow provider is 504 PORT_TIMEOUT` |
| C12 | `a provider's 503 is PORT_PROVIDER_UNAVAILABLE and a malformed answer is 502 PORT_ANSWER_INVALID` |
| C11 | `an idempotency key reaches the provider as one key per caller` |
| C10 | `another tenant's provider is never called` |
| C19 | `kn-notify's registry version declares its action, its job and kn-notify.send` |
| C20 | `the email tool is kn-notify.email, a module tool, and notify.email is gone` |
| R6, C20 | `a flow's kn-notify.email step queues its mail with its run and its actor` |
| R4, C22 | `a module sends mail through kn-notify.send, logged as its own` |
| R9, C22 | `a module cannot send a template with a secret variable` |
| C22 | `module mail over the tenant's hourly cap is Notify.LimitExceeded` |
| C29 | `a packaged template outside the module's namespace blocks the plan` |

Internal rules, as unit and integration tests in the repos:

| Rule | Test | Where |
|---|---|---|
| C1 | `core_modules::manifest::tests::port_namespace_unique_and_self` (the seed too) | kn-core |
| C6 | `kn_core::authz_it::module_installs::port_calls::bodies_are_never_logged` (a secret-marked input, output and cause in no log line or span); `kn_notify::ports::it::bodies_are_never_logged` | kn-core, kn-notify |
| C10 | `core_modules::ports::tests::a_distribution_namespace_resolves_only_to_the_distribution_version` | kn-core |
| C2, C3, C5 | `core_modules::contributors::provides::*`; `core_modules::plan::tests::required_port_needs_an_enabled_or_distribution_provider` (extended: version or later, `provider` and `description` in the consent), `::uninstall_of_a_required_provider_is_in_use`, `::an_upgrade_that_drops_a_required_port_is_in_use`, `::an_optional_dependant_does_not_block` | kn-core |
| C8–C12 | `kn_core::authz_it::module_installs::port_calls::checks_run_in_order_and_call_nothing`, `::the_consent_not_the_manifest`, `::the_provider_gets_its_own_token_and_the_caller_claim`, `::answer_mapping` (each row of C12), `::the_deadline_is_the_least`, `::rate_per_caller_install`, `::a_disable_on_one_replica_holds_on_the_next_call` | kn-core integration |
| C9 | `kn_core::internal::tests::port_calls_need_the_token_and_a_requiring_system_module`, `::port_calls_take_the_module_and_tenant_from_the_system_call` (a body `module` or `tenantId` is `400`; a token without a call, a bad digest and a replayed `jti` are `401`); `kn_jose::system_call::tests::*` (vectors) | kn-core, kn-sdk-rust |
| C11 | `core_modules::ports::tests::call_id_is_scoped_by_tenant_caller_port_op_and_key` | kn-core |
| C13 | `kn_core::tests::module_port_settings_definitions` | kn-core |
| C15 | `core_modules::native::tests::aud_htu_and_sub_use_the_native_base`, `::no_access_token`, `::no_redirect_and_the_deadline`, `::a_platform_credential_test_has_no_tenant_claim`; `kn_notify::module_calls::tests::platform_scope_only_on_credential_tests`; `kn_jose::call::tests::native_base`, `kn_jose::verify::tests::native_and_http_audiences_never_cross` (vectors) | kn-core, kn-sdk-rust |
| C16 | `kn_core::config::tests::native_module_urls_parse_and_refuse`; `kn::tests::native_module_urls_are_the_loopback_and_explicit_is_refused` | kn-core, kn |
| C17 | `core_modules::native::tests::admission_needs_a_version_and_an_address` | kn-core |
| C18 | `kn_notify::module_calls::tests::m1_to_m12_on_the_native_base`, `::keys_refetch_on_config_changed_and_unknown_kid`, `::a_refused_call_reads_no_body` | kn-notify |
| C19 | kn-protocol `npm run check` (both manifests validate; digests) | kn-protocol |
| C20 | `kn_notify::tools::it::a_retry_of_one_visit_mails_once` (two attempts, one `visitId`), `::sent_by_is_the_caller_claim`; `core_flow_runs::engine::tests::action_call_carries_the_visit_id` | kn-notify, kn-core |
| C21 | `kn_notify::api::tests::the_job_route_runs_retention`; `core_jobs::run::tests::a_native_job_is_called_at_its_address` | kn-notify, kn-core |
| C22 | `kn_notify::ports::it::source_is_the_callers`, `::a_tenant_caller_cannot_send_a_secret_variable`, `::module_mail_is_capped_per_tenant_and_a_replay_is_not_counted`, `::dedupe_on_the_idempotency_key` | kn-notify |
| C23 | `kn_core::authz_it::vault::a_native_owner_tests_its_type` (the body unlogged); `kn_notify::credential_test::it::*` (on the new route) | kn-core, kn-notify |
| C24 | the `route_table` snapshot of kn-notify (no `/internal/**` route); `kn_notify::api::tests::the_internal_token_opens_nothing` | kn-notify |
| C25 | `kn_identity::delivery::notify::tests::sends_through_the_broker`, `::answer_mapping` (only `output` confirms), `::a_pending_v1_intent_is_sent_as_v2`; kn-identity's existing delivery suites (`it::delivery`, `it::delivery::faults`) against a broker stand-in | kn-identity |
| C27 | `kn_core::module_seed::tests::a_seeder_withdraws_only_its_own_ids`; `kn_notify::migrate::tests::registers_its_version_and_content`, `::serve_waits_for_its_version`; `kn_core::wiring::tests::the_seed_names_no_kn_notify`; one seeder at a time: `kn_db::tests::exclusive::exclusive_runs_never_overlap`, `::an_exclusive_run_waits_for_its_key_only`, `::a_lost_exclusive_lock_fails_the_run` | kn-core, kn-notify, kn-db |
| C28 | `kn_core::wiring::tests::distribution_content_comes_from_the_registry`, `::a_new_distribution_version_reloads_on_config_changed`; `kn_core::authz_it::notify_seed::seeders_at_the_same_time_leave_the_hash_serve_checks` | kn-core integration |
| C29 | `core_modules::contributors::templates::key_must_be_the_modules` | kn-core |
| C30 | `core_flows::tests::port_is_not_a_kind` | kn-core |
| Wiring | `kn/tests/notify.rs › a_flow_email_step_reaches_the_smtp_sink_through_the_loopback_listener`, `› core_runs_notify_jobs_through_the_loopback_listener` (both now signed native calls), `› identity_mail_goes_through_core_to_notify`; `kn/tests/compose.rs` (C16's variables; no `KN_NOTIFY_INTERNAL_URL` in the Phase 4 split stack; D7's `depends_on`) | kn |
| rule 7 | core's route-table snapshot gains `POST /api/port-calls`, `POST /internal/port-calls`, `GET /internal/modules/module-call-jwks` | kn-core |

## 7. Contracts touched

kn-protocol:

- `schemas/module/manifest.v2.schema.json`: `provides[].description`, the `op` and port patterns,
  `jobs[].timeoutMs` by runtime (C1, C19); still `2.0.0-draft`. `module/openapi.yaml`:
  `POST /ports/{port}/{op}`, `POST /credential-tests/{type}`, the native base (C15) in "Authenticating
  the platform". The vectors gain native cases.
- New: `schemas/modules/port-call.v1` (the provider's request and answer), `port-calls.v1` (the
  resource), `credential-test-call.v1`; `schemas/ports/kn-notify.send.v1.schema.json`; `schemas/modules/system-call.v1` (C9's claims).
- `schemas/modules/action-call.v1`: `visitId` (C20). `tenant-module-plan.v1`: `capability.kind`
  `port`, the `requires` entry's `provider` and `description`.
- `openapi/core/port-calls.yaml` (new); `openapi/internal/modules.yaml`: `POST /internal/port-calls`,
  `GET /internal/modules/module-call-jwks`. `openapi/internal/notify.yaml` keeps only core's template
  read (C30).
- `modules/kn-notify/` (`2.0.0`: the manifest, `records/flow-tools.json`, `job-types.json`,
  `scheduled-jobs.json`, `platform/setting-definitions.json` with `notify.modules.max-sends-per-hour`,
  no `collections/`), `modules/kn-identity/` (`1.1.0`: `requires` `kn-notify.send`), `packages/core/collections/
  message-templates.json`; `modules/index.json` keeps kn-notify (kn-protocol lists every
  distribution module; kn-core's vendored index does not, C27).
- `schemas/notify/email-message.v1` and `openapi/notify/email-messages.yaml`: `source` `module`,
  the attribute `module`, `filter[module]` (C22).
- `schemas/config/types/flow-tools.v1` (no `port` kind), `message-templates.v1` (`moduleWrite`).
- `errors.yaml`: `PORT_NOT_DECLARED`, `PORT_PROVIDER_UNAVAILABLE`, `PORT_OPERATION_UNKNOWN`,
  `PORT_TIMEOUT`, `PORT_ANSWER_INVALID`, `MODULE_PORT_IN_USE`, `MODULE_TEMPLATE_KEY_NOT_OWN`, the
  constraints `portNamespace` and `portSelf`. Flow error names: `Port.Unavailable` goes.

kn-sdk-rust: `kn-jose` `call` and `verify` take a native base and the platform-scope credential test (C15); `system_call` builds and checks C9's call. kn-protocol's call vectors gain both.

## 8. Docs to update

- kn-core `CLAUDE.md` and `.claude/docs/modules.md` (ports, the broker, native calls, the registry as
  the source of distribution content), `settings.md` (C13), `docs/runbooks/modules.md` (a port call
  that fails; `KN_NATIVE_MODULE_URLS`).
- kn-notify `CLAUDE.md`: the module protocol routes, the verification (a security path), the port,
  the action and job keys, `seed-notify-module`, the token used for reads only.
- kn-identity `CLAUDE.md`: mail through the broker.
- kn-dev `CLAUDE.md`: rule 10 gains, under spec p4/07, kn-core `crates/core-modules/src/ports.rs`
  and `native.rs` and C9's handler in `crates/kn-core/src/edge/internal.rs`, kn-sdk-rust
  `crates/kn-jose/src/system_call.rs`, and kn-notify's `src/module_calls.rs` and `src/ports.rs`, with
  `.github/CODEOWNERS` in each repo to match; → All-in-one binary (the native address on the loopback, no
  `KN_NOTIFY_INTERNAL_URL`), → Split stack (`compose/overlays/split.p4.yaml`'s variables), → Phase 2 Notify
  integration (the job and tool through native calls).
- kn-dev `acceptance/automation/`: `email-step.spec.ts`, `support/mail.ts` and `support/retention.ts`
  take the tool `kn-notify.email` and the job type `kn-notify.email-log.retention` once
  `sliceBuilt('p4/07')`, the old keys before (the implementer's kn-dev PR; the case counts stay).
- Built specs this slice amends, each in the implementer's kn-dev PR with a pointer here:
  - p4/01 Annex A (`provides`, `jobs[].timeoutMs`), B1, and C22 (a seeder withdraws only its own
    ids, C27).
  - p4/02 C8 (`caller.source` `port`, `user_type` `SYSTEM`, the platform-scope credential test), C11
    (a native call does not go through `kn-egress`), M3 (a native module's keys come from
    `GET /internal/modules/module-call-jwks`) and M13 (C18); kn-jose's `Caller` doc.
  - p4/03 C12 and C29 (built here).
  - p4/04 C3 and C18 (a native job has no install: C17 admits it, not `TARGET_MISSING`), C5 (no port
    rows, no `Port.Unavailable`), C9, C17 (the native call replaces p3/04 C15's port) and C22.
  - p4/06 C2 (a distribution module's own migrate writes its edge routes through
    `core_modules::seed::register`, C27).
  - p3/10 C2–C4 (the module tool port and `notify.email`), p3/04 C15 (the module job port), p3/05
    C17 (the credential test's transport), p2/07 (`notify.send` becomes `kn-notify.send`).
  - README row 07 ("as the caller's principal": D1) and design call 3's last sentence (C26).
- [`README.md`](README.md)'s slice table and status line; this status line.

## 9. Review

The reviewer bot reviewed this spec at 66f0ee7 (kelta-io/kn-dev#534): 2 blockers, 7 major, 6 minor.
Every finding is accepted and fixed in this PR:

| # | Finding | Disposition |
|---|---|---|
| 1 | blocker: a tenant module named `notify` could provide `notify.send` | C1 has no seed exemption: the port is `kn-notify.send`, and a tenant id never starts `kn-`. C4 and C10 resolve a distribution namespace only to the distribution version. The namespace case also refuses a tenant `kn-notify.send` |
| 2 | blocker: on `/internal/port-calls` the body names the caller | C9: the caller and tenant come from a `kn-system-call+jwt` signed with identity's ring (body digest, single-use `jti`, 60 s); a body `module` or `tenantId` is `400`. C25, Annex C, tests |
| 3 | major: a platform credential test has no tenant | C15: one platform-scope call, `scope: "platform"`, accepted only on `/credential-tests/{type}`; C18's M13; p4/02 C8 and M13 amended (§8) |
| 4 | major: the platform cannot call a port; the acting user is lost | R2 is kept in part; X3 gives slice 13 the `platform` caller, `onBehalfOf` and a data-chosen provider, so core names no module; §4 row |
| 5 | major: kn-identity's key, failure mapping and frozen request | C11, C25, Annex C: the intent UUID; only `output` confirms and every other answer stays retryable, as today; envelope version 2, with version-1 rows mapped at send; test |
| 6 | major: secrets in port-call bodies | C6: bodies are `Sensitive`, never logged, in spans, metrics or errors; tests in core and kn-notify |
| 7 | major: amended built specs not listed | §8 lists p4/01 C22, p4/02 C8, C11, M3, M13, p4/04 C3, C5, C17, C18, p4/06 C2, p3/10, p3/04, p3/05, p2/07 and README row 07 |
| 8 | major: the C2 case republished one version with another base URL | The case installs the stored version |
| 9 | major: the cap's scope and the case's count | C22: the tenant's module mail in the last hour, scopes as p3/10 C13; `moduleMailInLastHour` pages the log |
| 10 | minor: `CallKind::Port`, `core-api/src/modules/` | `CallKind::Provides`, `crates/core-modules/src/api.rs` |
| 11 | minor: an overlay cannot drop `KN_NOTIFY_INTERNAL_URL` | C16: `!override`, and `kn/tests/compose.rs` asserts it is gone |
| 12 | minor: D7's migrate order is false in split | D7: `kn-core` depends on `kn-notify-migrate` in `compose/overlays/split.p4.yaml`, and Jobs are ordered the same way |
| 13 | minor: the UUIDv5 namespace is not a UUID | C11 gives `5fe5ef97-380a-4c88-8200-b3f11752057a`, in kn-protocol with vectors |
| 14 | minor: the upgrade case checks only the code | It asserts `meta.dependants` and covers the lowered version |
| 15 | minor: trust decisions outside rule 10's paths | The status line and §8 name C9's handler, `kn-jose`'s `system_call` and kn-notify's `ports.rs` |

### As built (2026-11-13)

What the build changed or left, each with its reason. Where a rule above and a note here differ,
the note is the build.

- **The system call's audience is fixed** (C9): `aud` is `kn-internal://kn-core/internal/port-calls`
  (kn-jose `system_call::AUDIENCE`), not core's internal base URL, so kn-identity signs the same call
  whatever address it reaches core at (the loopback listener in `kn serve`, `KN_CORE_URL` in split).
  The header is `Kn-System-Call`, an RS256 JWT (`typ` `kn-system-call+jwt`) of identity's ring.
- **The C9 route lives in `kn_core::internal`** (`crates/kn-core/src/internal.rs`), not in
  `crates/kn-core/src/edge/internal.rs`; CLAUDE.md rule 10 and kn-core's CODEOWNERS name it.
- **The replay guard is per process** (C9): a `jti` is held in a TTL map of the replica that
  verified it. A replay to another replica within the call's lifetime (at most 60 s) is not
  refused by the guard; the body digest, the short lifetime and kn-notify's dedupe on the call's
  idempotency key bound it.
- **Identity's keys are read on demand** (C9): core reads kn-identity's JWKS at the first system
  call, then again on an unknown `kid`, at most once per 10 s, one fetch at a time.
- **D7 is the choice** (C28): distribution content is read at startup only. Every process that
  builds the system collection registry calls `kn_core::module_seed::load_distribution` first:
  serve, `migrate`, `protection`, `config`, `ui`, kn-identity's bootstrap, and kn-notify's migrate
  and serve. `load_distribution` runs its connect, read and close under one 20 s deadline (the pool's
  acquire timeout, kelta-io/kn-core#250); a database that does not answer leaves core's compiled
  index, and serve's `module registry seed` then waits for a restart if the registry holds modules
  outside it. A kn-notify package change needs core's replicas restarted. The split stack orders
  `kn-core` after `kn-notify-migrate` (`compose/overlays/split.p4.yaml`). So a `kn serve` started on an
  empty schema needs a restart after `kn migrate`: `kn/tests/process.rs ›
  serve_names_kn_migrate_until_migrated` restarts it (spec p1/02 R13, C16 still hold: 503 and
  "run `kn migrate`" before, 200 after). Its `module registry seed` names the restart ("restart it
  once `kn migrate` has run") only when it rechecks after migrate registered kn-notify: core's
  check can pass between migrate's `seed-module-registry` and `seed-notify-module` (seen in CI),
  and then that process turns ready without kn-notify's content. A kn-core follow-up: the check
  should also wait for the modules that the distribution's own seeders register.
- **Native calls need the module issuer** (C15, spec p4/02 C8): core signs a native call with
  `iss` = `{platform.public-base-url}/api/modules`, so while that setting is blank every native
  call fails with `MODULE_SIGNING_UNAVAILABLE`: kn-identity's mail (retried until the setting is
  set), the `kn-notify.email` action, kn-notify's jobs and the `smtp-login` credential test (503).
  The stacks set it in `scripts/stack-origin.sh`, and each `kn/tests/notify.rs` case sets it.
- **`register` lives in `kn_core::module_seed`**, not in `core_modules::seed` (C27), because it
  writes through core's loader, outbox and edge steps. It is not one `PlatformTx`: the checks read
  the registry in their own read, and the content, the edge files and last the `module_version` row
  are written in turn, each with its config event. The row is written last, so a stored row means
  its content is there, and a rerun writes nothing.
- **Outside seeders install tenant content** (C27): a seeder outside core's index (kn-notify's
  `seed-notify-module`) installs the distribution set into every tenant after its row is stored, as
  core's `load-core-metadata-package` does, since that step ran before it.
- **Seeders take turns** (C27, C28; added 2027-01-01). Without a lock, two seeders that each
  registered a new version could each install a set without the other's, and the last
  `package_state` was a hash no serving process computes: core stayed not ready ("the installed
  core package differs") until a migrate ran again. Seen on a split install whose migrate Jobs ran
  together; `kn migrate` and the compose stacks run the steps in turn. `kn_core::module_seed`
  now runs each seeder under `kn_db::Db::exclusively`.
- **Native async actions are refused** (C14): a `runtime: native` action answers synchronously; a
  native module has no principal to complete a task with.
- **C23 is checked at call time**: a credential type owned by `module:<id>` is tested by a native
  call of its owner, admitted when a non-withdrawn distribution version of the owner declares a
  native capability and the owner has an address in this process; otherwise the test answers `503`
  and records nothing (kn-core `crates/kn-core/src/vault/native.rs`). Storing a `testable` type is
  not where the owner is checked.
- **The C16 warning repeats at each startup**: the startup task `module registry seed` warns about
  each `KN_NATIVE_MODULE_URLS` id that no non-withdrawn distribution version declares a native
  capability for, once per process.
- **Leftovers still name kn-notify**: the vault capability `notify.smtp`, kn-notify's settings
  (`notify.*`) and its credential type `smtp-login` keep their names; they are data owned by
  `module:kn-notify`, and C30 lists what goes.
- **kn-notify's package is also a test fixture in kn-core** (`tests/fixtures/modules/kn-notify/`), so
  core's tests of a seeder outside its index, the native transport and the credential test run
  without kn-notify. No kn-core source names kn-notify (C27).
- **kn-identity's test of a pending version-1 intent** is
  `kn_identity::delivery::crypto::tests::a_pending_v1_intent_is_sent_as_v2`, beside the envelope it
  opens, not in `delivery::notify::tests`.
- **The Phase 4 split stack drops `KN_NOTIFY_INTERNAL_URL` with `!override`** (C16): a `!reset` of
  the one key does not hold across compose's chain of override files (checked on Compose 2.29), so
  `compose/overlays/split.p4.yaml` restates kn-core's and kn-identity's whole `environment`, and
  `compose/overlays/split.p4.test.yaml` sets kn-identity's `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` again, since
  the override drops `compose/overlays/split.test.yaml`'s value. `kn/tests/compose.rs ›
  phase_four_split_stack_reaches_notify_natively_and_sets_no_notify_internal_url` checks every
  restated value against `compose.split.yaml`'s.
- **`kn/tests/notify.rs › identity_mail_goes_through_core_to_notify`** checks two sends: the
  password-changed notice kn-identity itself sends when the admin redeems the claim link, and a
  system call the test signs with the stack's identity key (`JWK_SET`) as kn-identity's delivery
  client does, which reaches the SMTP sink once, answers the first message on a repeated
  idempotency key, and is refused without the call, with another body's call and on a replayed
  `jti`. Since kn-identity's own notices now reach each case's SMTP server, the `notify.rs` sinks
  run on a thread of their own (a sink on the test's runtime stalled `kn serve`'s shutdown while
  kn-notify was mid-delivery) and each case reads the message with its own subject.
- **A case fixed on its first run** (2026-11-13, local all-in-one Phase 4 test stack):
  `acceptance/modules/tests/ports.spec.ts › a module sends mail through kn-notify.send, logged as
  its own` sent the recipient's address as part of its `idempotencyKey`, and C8's pattern has no
  `@` (core answered `400 pattern`, as it should). The case now uses the address's local part.

## Annex A — kn-notify's manifest (`2.0.0`)

```json
{
  "protocolVersion": 2,
  "id": "kn-notify",
  "version": "2.0.0",
  "name": "Kelta notify",
  "description": "Email: the SMTP relay, message templates, the email log, the kn-notify.email flow action and the kn-notify.send port.",
  "tier": "platform",
  "package": { "path": "kn-package.json", "sha256": "<the package document's digest>" },
  "actions": [{ "key": "email", "runtime": "native", "timeoutMs": 30000 }],
  "jobs": [{ "key": "email-log.retention", "runtime": "native", "timeoutMs": 600000 }],
  "provides": [
    {
      "port": "kn-notify.send",
      "version": 1,
      "description": "Sends email from your tenant with its message templates.",
      "operations": [{ "op": "send", "runtime": "native", "timeoutMs": 10000 }]
    }
  ]
}
```

The `smtp-login` credential test is not a manifest entry: core finds it from the type's `owner` and
`testable` (C23).

## Annex B — A port call

The requirer, as its principal, through the edge:

```http
POST /acme/api/port-calls HTTP/1.1
Authorization: Bearer <the requirer's principal token>
Content-Type: application/vnd.api+json

{ "data": { "type": "port-calls", "attributes": {
    "port": "acc-crm.lookup", "op": "find", "input": { "email": "ada@example.com" },
    "idempotencyKey": "order-17" } } }
```

Core, to the provider:

```http
POST /ports/acc-crm.lookup/find HTTP/1.1
Host: crm.example
Authorization: Bearer <kn-module-call+jwt: sub the provider install, caller {sub: requirer principal, user_type: SERVICE, source: port}>
Kn-Access-Token: <the provider's principal token>
Content-Type: application/json
Idempotency-Key: 5b0e…   (UUIDv5 of tenant, caller, port, op and key)

{ "callId": "5b0e…", "port": "acc-crm.lookup", "version": 1, "op": "find",
  "input": { "email": "ada@example.com" },
  "caller": { "module": "acc-shop", "tier": "tenant", "tenantModule": "0193f5a2-…" },
  "timeoutMs": 10000 }
```

The provider answers `200 {"output": {"customerId": "C-9"}}` or `200 {"error": {"name":
"Crm.NotFound"}}`; the requirer gets `201` with `outcome`, `output` or `error`, `provider:
"acc-crm"` and `durationMs`. A native provider is called at `{native address}/ports/kn-notify.send/send`
with `aud` `kn-native://kn-notify` and no `Kn-Access-Token`.

## Annex C — kn-identity's send through the broker

```http
POST /internal/port-calls HTTP/1.1
Authorization: Bearer <KN_INTERNAL_TOKEN>
Kn-System-Call: <kn-system-call+jwt: sub kn-identity, tenant_id 019a…, body_sha256, jti, exp>
Content-Type: application/json

{ "port": "kn-notify.send", "op": "send",
  "input": { "to": "ada@example.com", "templateKey": "user.invite", "locale": "en",
             "variables": { "firstName": "Ada", "actionUrl": "https://…", "expiresAt": "…" },
             "record": { "type": "users", "id": "019a…" } },
  "idempotencyKey": "<the delivery intent's UUID>", "timeoutMs": 5000 }
```

Answer `200 {"port": "kn-notify.send", "op": "send", "version": 1, "provider": "kn-notify",
"outcome": "output", "output": {"id": "…", "status": "QUEUED", "locale": "en", "replayed": false},
"error": null, "durationMs": 41}`.
