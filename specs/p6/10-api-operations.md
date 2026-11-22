# P6.10 — API calls from flows: `apis`, approved hosts and the `api-operation` tool (security)

> **Status:** ✅ Built 2026-11-22: kelta-io/kn-dev#746, and the stand-in image re-pinned for
> its echo API (C20) by the PR that follows it; see "As built" below §6. The suites first run at
> slice 11's gate. ⚪ Drafted 2026-11-19. Craig approved the Phase 6 slice list and decided its Q1 on
> 2026-11-19: of the tenants due to move, one uses API-call flow steps and none has an API spec, so
> the call comes first and spec import ranks below it (`README.md` → Decisions). §5 holds this
> slice's product questions. **Security slice**: the reviewer bot reviews this spec on its PR, and
> §9 records the disposition of each finding: the bot reviewed it on kelta-io/kn-dev#698 and every finding is accepted. Its code PRs send tenant data to outside hosts with
> vault secrets, so they touch security paths: `core-vault` (three credential types and the
> capability `flows.api-operation`), kn-sdk-rust `kn-egress`, and the new paths of §7 → Security
> paths. They wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-sdk-rust, github-stand-in, kn-dev (monorepo directories).
> kn-shell needs no code: the pages are seeded views (C16). · **Extractor session:** p6/10
> extraction, 2026-11-19 · **Implementer session:** a later session, not this one.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` (checkout
> `~/GitHub/emf`). Trust the code at that SHA over any doc. It shows what users need done, not how
> Kelta Next does it.

Reference prefixes: I = `kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration`,
W = `kelta-worker/src/main/java/io/kelta/worker`, RC = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime`,
UI = `kelta-ui/app/src`. Kelta Next prefixes: KC = `kn-core/crates/kn-core/src`, P = `kn-protocol/`,
E = `kn-sdk-rust/crates/kn-egress/src`.

## 1. Scope

Inventory rows: `external-data.call-api` (this slice turns it `port`, Phase 6). The row
`external-data.api-specs` stays `later` (§5 Q1): no tenant due to move has an API spec. Merged
here: `core.flows.http-callout` (`README.md` → Cut or merged: a raw call is an operation of a
one-operation API).

A flow calls an outside HTTP API as one of its steps. Kelta Next splits the job into three
pieces of tenant configuration, each written by a different role:

- **Approved hosts** (`egress-hosts`): the outside hosts this tenant's flows may call. An admin with
  the new permission `MANAGE_EGRESS` approves each host. Nothing reaches a host that is not on the
  list, and the platform's private-range block still applies under it.
- **Credentials**: three new vault types, `api-key`, `basic-auth` and `bearer-token`. Each binds its
  secret to one base URL (spec p3/05 C7). An admin with `MANAGE_CREDENTIALS` writes them, as today.
- **APIs** (`apis`): a base URL on an approved host, an optional credential bound to that base URL,
  and the API's operations: method, path template, parameters, body and response. A flow author
  with `MANAGE_WORKFLOWS` writes them.

Each operation of an `apis` item appears in the `flow-tools` catalog as a tool of kind
`api-operation` (spec p3 design call 4), with the key `api.<api>.<operation>`. A flow's task names
the tool, and its parameters fill the path, query, headers and body from the run state. Core sends
the call through `kn-egress`, adds the credential's secret at the last moment, enforces the
timeout, and returns `{status, headers, body}` as the task's result. The secret never enters the
run state, a step log, an error, a log line or a trace.

Black-box cases: `acceptance/automation/tests/api-operations.spec.ts` (`forSlice('p6/10')`),
against an echo API added to the test stacks' GitHub stand-in (C20). It moves no gate suite; slice
11 adds its cases to the Phase 6 gate group of the tenant that uses them.

### Production usage (read 2026-11-19, aggregates only)

Read-only aggregates from the reference's production database, in `BEGIN READ ONLY`
transactions, as `inventory/gen/rowcounts.py` reads it. No tenant identifier or hostname is read
out. "Active" means a step of an active flow; steps inside map iterators count.

| Fact | Count |
|---|---|
| `CALL_API` steps | 32, in 21 flows of 4 tenants; **18 active**, in 10 flows of 2 tenants |
| Mode | `raw` 32 of 32; `operation` mode 0 |
| API specs | 2 specs with 346 operations, in 1 tenant; no flow step names one |
| Replay cache (`api_call_idempotency`) | 633 rows, none in the tenant due to move |

**The tenant due to move** (6 active flows with a call, 12 steps; 77 runs in 30 days, all
completed):

| Fact | Value |
|---|---|
| Trigger | scheduled (6 of 6 flows) |
| Method, body | `GET` 12 of 12; no body |
| URL | the whole URL comes from the run state (`${$.url}`), on 1 public `https` host; 1 path shape and 1 query key set |
| Credential | `credentialRef` comes from the run state; 1 distinct credential, an API key sent as a **query parameter** |
| Headers | `Accept` only |
| Where | inside map states with `MaxConcurrency` 4 or 5 |
| Error handling | `Catch` `States.ALL` on every step, `Retry` on `States.TaskFailed` (3 attempts) on most; a `ResultPath` on every step; no `TimeoutSeconds` |
| Calls | 36,558 in 30 days; up to 500 per run; peak 500 a minute |
| Answers | every one `200` JSON; largest body 16.5 KB; nothing truncated; no retry ever ran |
| Duration | p50 119 ms, p95 654 ms, max 1.9 s |
| Response mapping, idempotency settings, query or path params | none (`responseMapping` 0, `idempotency` 0) |

The other tenant with active calls is not due to move: 4 flows, 6 `POST` steps with a JSON object
body and an API key or bearer token, 5 of them to a plain `http` host inside the cluster.

### Terms

| Term | Meaning |
|---|---|
| approved host | An `egress-hosts` item: a host and port this tenant's calls may reach. |
| API | An `apis` item: base URL, optional credential, operations. |
| operation | One entry of an API's `operations`: method, path template, parameter and body schemas, response. |
| api tool | The `flow-tools` row core derives from one operation (C3). |
| visit | One entry of a run into a task state (spec p3/10 C3). Its **call id** is kept across that state's retries and a crash resume. |
| injected values | What the credential adds to a request: the secret, the prefixed key, the `Basic` token. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow step calls an outside HTTP API with a method, a URL, query parameters, headers and a JSON body built from the run state. | `I/handlers/CallApiActionHandler.java:263-327` |
| R2 | The step names a stored credential by reference, never a secret; the platform applies it per type: an API key as a header or a query parameter with an optional prefix, a bearer token, or basic auth. | `CallApiActionHandler.java:144-157`, `:381-430` |
| R3 | No injected value appears in the step's result, its URL, its error or any persisted log. | `CallApiActionHandler.java:66-70`; `I/handlers/CredentialInjection.java` |
| R4 | A destination that resolves to a private address is refused and nothing is sent. | `CallApiActionHandler.java:57-62`, `:181-186`; `RC/outbound/OutboundUrlGuard.java` |
| R5 | A call has a connect timeout, an overall deadline and a response size cap. | `CallApiActionHandler.java:82-85` (10 s, 60 s, 1 MiB) |
| R6 | An error answer fails the step with a named error that tells a client error from a server error and from a timeout or refusal, so Retry and Catch can target it. | `CallApiActionHandler.java:52-55`, `:192-202` |
| R7 | A JSON answer is parsed into data; another answer is kept as text; the status code is in the result. | `CallApiActionHandler.java:488-504` |
| R8 | A non-idempotent call carries an `Idempotency-Key` header, so a retry does not repeat its effect upstream. | `CallApiActionHandler.java:159-169`, `:436-473` |
| R9 | The result lands where the step says, and can be reshaped before it does. | `responseMapping`, `CallApiActionHandler.java:506-515`; `ResultPath` (spec p3/02 R9) |
| R10 | A named operation fixes the method and path, and the API fixes the base URL; the step fills the parameters. | `buildFromOperation`, `CallApiActionHandler.java:263-300` |
| R11 | A method outside `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE` is refused on save. | `CallApiActionHandler.java:76-77`, `:229-261` |
| R12 | A credential of another tenant is never used. | `W/service/credential/CredentialResolverImpl.java` (per-tenant lookup) |
| R13 | Calls run inside map states in parallel, bounded by the map's concurrency. | prod: maps with `MaxConcurrency` 4–5 around every step of the moving tenant |

## 3. Deliberate changes

### Configuration

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`apis` is a tenant config type** (P `schemas/config/types/apis.v1.schema.json`), resource `/api/apis`, natural key `name` (`^[a-z][a-z0-9-]{0,39}$`, so a tool key stays within `flow-tools`' 100 characters, C3). Attributes:<br>- `displayName`, `description`;<br>- `baseUrl`: an absolute `https` URL without userinfo, query or fragment, stored in WHATWG form without a default port or trailing slashes (spec p3/05 C7's normalization); its `host:port` must be an approved host (C2), else `400 egressHostNotApproved` at `/data/attributes/baseUrl`;<br>- `credential` (optional): `x-kn-ref` `{type: credentials, by: key, scope: tenant, onDelete: restrict}` with `credentialTypes: ["api-key", "basic-auth", "bearer-token"]`: a missing credential, one of another tenant, or one of another type is `400 reference` (spec p3/05 C12; the detail names the accepted types), checked first; then the credential's `baseUrl` property must equal the API's `baseUrl`, else `400 credentialBindingMismatch` at `/data/attributes/credential`;<br>- `timeoutSeconds` (optional, 1 to `apis.call.max-timeout-seconds`);<br>- `operations`: 1 to `apis.max-operations` entries (Annex A), unique `key`.<br>Reads need `MANAGE_WORKFLOWS`, `VIEW_SETUP` or `MANAGE_CREDENTIALS` (as built, below); writes need `MANAGE_WORKFLOWS` (the type's `readPermission` and `writePermission`, spec p2/04). The quota `quota.apis` counts items (default 50, `409 QUOTA_EXCEEDED`). | yes | Same job as today's spec plus `raw` step, one shape. An OpenAPI import, when it comes (§5 Q1), converts a document into this item; nothing else changes |
| C2 | **`egress-hosts` is a tenant config type**, resource `/api/egress-hosts`, natural key `host` (a DNS name, lower case, A-label form, no trailing dot, no wildcard; `^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)+$`, and the WHATWG host parser must yield a domain, not an IPv4 address: so `203.0.113.7`, `0x7f.1` and any name whose last label is a number are refused), `port` (default 443; must be in the platform setting `net.egress.allowed-ports`, else `400 portNotAllowed`), `description`. Reads need `VIEW_SETUP`; writes need the new system permission **`MANAGE_EGRESS`** ("Approve the outside hosts this tenant's flows may call"), granted to the System Administrator profile by the core package. An `apis` item's `baseUrl` is a graph edge to its host's item (spec p2/08), so deleting an approved host that an API uses answers `409 IN_USE`. Approval never opens a private address: `kn-egress` still applies `net.egress.denied-cidrs` after resolving (spec p3/05 C18). An API call's `kn-egress` policy takes its allowed hosts from the platform setting **`apis.call.private-hosts`** (guard, exact `host:port`, default empty) and **never from `net.egress.allowed-hosts`**, which other consumers share (credential tests, the git connector, module calls). So a tenant that approves a host the operator listed for another purpose still reaches only its public addresses. | yes | Today any flow author can send any record to any public host. Who may send data out is a separate decision from who writes flows |
| C3 | **Each operation is a derived `flow-tools` row.** Writing an `apis` item writes, in the same `TenantTx`, one `flow-tools` row per operation: key `api.<api>.<operation>`, `kind: api-operation`, `owner: core`, `category: api`, `displayName` and `description` from the operation, `api` (`x-kn-ref` to `apis` by `name`) and `operation` (the key), `inputSchema` and `outputSchema` from Annex B, `errors` from C11, `idempotent` and `retry` from C9 and C11. Rows of a removed operation are deleted in the same write. A derived row is read-only to every caller and every apply (`403 derivedRow`), is not in the tenant's tree or a bundle (it is recomputed from its `apis` item), and changes only through its item's write. That write enqueues `ConfigChanged` for both `apis` and `flow-tools` through the outbox in the same `TenantTx`, so every pod's `flow-tools` registry refreshes in its handler (rule 3). A tool key is at most `4 + 40 + 1 + 50 = 95` characters (operation keys are `^[a-z][a-z0-9-]{0,49}$`). **In a plan** (spec p2/31) or a bundle: the planned `apis` items' tool rows are derived in memory before flows are validated; steps run `egress-hosts`, then `credentials`, then `apis`, then `flows`; removing an operation in the same plan as the flows that stop using it is checked against the planned graph. `egress-hosts` and `apis` items are in the tenant tree and bundles like any config item; a credential is there without its secret (spec p3/05 C3). A flow task that names an api tool is a graph edge to the tool row, so removing an operation or an API that an active or inactive flow uses answers `409 IN_USE` at `/data/attributes/operations/<i>` or on the delete. A package check refuses any package `flow-tools` key that starts `api.` (`toolKeyReserved`), and tenant subflow keys start `tenant.` (spec p3/02 C11), so no key collides. A task naming an `api.` key that no row has is `422 FLOW_TOOL_UNKNOWN` at `/data/attributes/definition/states/<state>/tool` (spec p3/02 C3). The `flow-tools` schema's `api-operation` kind stops being reserved. | yes | spec p3 design call 4. One write of the API gives the designer its tools, and the flow validator stays unchanged: "the task's tool exists and its parameters match its `inputSchema`" (spec p3/02 C3) |
| C4 | **The task's parameters** are the api tool's `inputSchema` (Annex B): `path`, `query`, `headers` and `body`, each present only when the operation declares it. Dynamic values are `.$` queries over the run state (spec p3/02 C2). A top-level task reads `$.input.<key>` (spec p3/03 C2: every trigger starts the run as `{input, trigger, run}`); a task in a map item reads `$.item` and `$.context` (spec p3/03 C10). Example, the moving tenant's step after conversion: `{"type": "task", "tool": "api.catalog.get-detail", "parameters": {"path": {"id.$": "$.item.id"}}, "resultSelector": {"detail.$": "$.body"}, "resultPath": "$.detail", "catch": [...], "next": "Parse"}`. A missing path fails the step `States.PathNotFound` (spec p3/03 C7); resolved parameters outside the schema fail it `States.ParametersInvalid` before anything is sent. | yes | One run-state shape (CLAUDE.md pitfall). Today the step read `${$.url}` from whatever the state held |

### Sending a call

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **Building the request**, in this order, all before any credential is opened:<br>1. **URL**: `baseUrl` + the operation's `path`, each `{name}` replaced by its value from `path`, percent-encoded as one path segment (RFC 3986 `pchar`; `/`, `?`, `#`, `\` and `%` are encoded). A value that is empty, `.` or `..` fails `States.ParametersInvalid`. The template's literal segments refuse `.`, `..` and their percent-encoded forms (`%2e`, `%2E`, mixed), `%2f`, `%5c`, and empty segments, on save (`400 pathNotAllowed`). After the URL is built, core checks it serializes to `baseUrl` + `/` + the rest, else `States.ParametersInvalid`, so a call never leaves the credential's bound base path.<br>2. **Query**: each `query` member in the operation's declared order; a scalar is its JSON text form (a string as is); an array repeats the name; `null` omits it. Encoded as `application/x-www-form-urlencoded`.<br>3. **Headers**: each `headers` member, a string without CR, LF or NUL. The **deny list**, compared case-insensitively: `Authorization`, `Proxy-Authorization`, `Cookie`, `Host`, `Content-Length`, `Content-Type`, `Content-Encoding`, `Accept-Encoding`, `Transfer-Encoding`, `Connection`, `Keep-Alive`, `TE`, `Trailer`, `Upgrade`, `Idempotency-Key`, `Forwarded`, any `Proxy-*`, any `Sec-*`, any `X-Forwarded-*`. A declared header on it, or equal to the API key credential's header `name`, is refused on save (`400 headerNotAllowed` at its pointer in `operations`). **At call time** the derived `inputSchema` has `additionalProperties: false` on `path`, `query` and `headers` whatever the operation says (Annex B), and core checks the resolved names again: a header on the deny list or equal to the current credential's header `name`, or a query name equal to the current credential's query `name`, fails `States.ParametersInvalid` before anything is sent (a credential's `name` can change after the API is saved). `Accept` defaults to `application/json`; `Accept-Encoding: identity` is sent. No `traceparent`, cookie or ambient credential is sent.<br>4. **Body**: only for `POST`, `PUT` and `PATCH`, when the operation declares one: the JSON text of `body` with `Content-Type: application/json`, at most `apis.call.max-request-bytes` (else `States.ParametersInvalid`).<br>5. The tenant's call budget (C13). | yes | R1, R10. Today a whole URL could come from the state, so a value could pick the host |
| C6 | **Credentials.** Three `credential-types` entries in core's package, `scopes: [tenant]`, `testable: false` (no generic endpoint to test against), each binding its secret to `baseUrl` (`x-kn-secret-binding`, a URL normalized as C1):<br>- **`api-key`**: properties `baseUrl`, `in` (`header` \| `query`) and `name` (a header name or a query parameter name, `^[A-Za-z0-9!#$%&'*+.^_\`\|~-]{1,100}$`), all three binding: changing where the key goes clears the secret, is a destructive plan step and needs PAT consent (spec p3/05 C7, C10). A header `name` on C5's deny list is refused (`400 headerNotAllowed`). `prefix` (optional, ≤ 50, e.g. `Token `); secret `{value}`, at least 8 bytes.<br>- **`bearer-token`**: properties `baseUrl`; secret `{token}`, at least 8 bytes. Sent as `Authorization: Bearer <token>`.<br>- **`basic-auth`**: properties `baseUrl`; secret `{username, password}`, the password at least 8 bytes; a `username` with `:` is refused (RFC 7617). Sent as `Authorization: Basic <base64>`.<br>A new read capability **`flows.api-operation`** (spec p3/05 C13) opens it: consumer kn-core's flow engine; the credential chosen by the `apis` item's `credential` field, never by a step parameter or the run state; types the three above; scope tenant; **destination check**: the API's normalized `baseUrl` equals the credential's. It refuses an inactive credential and one without a secret. The secret is opened per call, held in a `Secret<…>` only until the request is handed to `kn-egress`, and every header it fills is marked sensitive. Its audit follows spec p3/05 C19 (one entry per credential per `vault.read-audit-window-seconds`), so 500 calls a minute are not 500 audit rows. Any author with `MANAGE_WORKFLOWS` may name any credential bound to the API's base URL; a narrower `consumers` list on a credential is not built (§4). | yes | R2, R12. Today any flow author could open any credential of the tenant by naming it, from the state if they liked (the moving tenant does) |
| C7 | **Sending.** Core reads the `apis` item, its operation and the approved host inside the step's `TenantTx` (never from a cache), and checks the URL's `host:port` is an approved host. Deletion is `409 IN_USE` (C2), so this guards an edit of an approved host's `port` and a plan that slips past the graph: `Api.DestinationBlocked`. Then `kn-egress` sends it with the platform policy (spec p3/05 C18) and the allowed hosts of `apis.call.private-hosts` (C2): `https` only, ports in `net.egress.allowed-ports`, every resolved address outside `net.egress.denied-cidrs`, one lookup, TLS verified, no proxy, **no redirect** (a `3xx` is an answer, C10). Plain `http` and private destinations are not reachable by any tenant setting. A response with a `Content-Encoding` other than `identity` is `Api.InvalidResponse`. | yes | R4. Today `GET` followed 3 redirects, each re-checked; with the host fixed by the API a redirect would lead off the approved host |
| C8 | **Timeouts are enforced** (rule 8). The task's timeout is the task's `timeoutSeconds`, else the operation's, else the API's, else `apis.call.default-timeout-seconds` (default 30), at most `apis.call.max-timeout-seconds` (default 120; a larger value is refused on save at its pointer, `maximum`). It is the `kn-egress` total limit and an outer timer, and on expiry raises `States.Timeout` (spec p3/03 C8). The connect limit is `apis.call.connect-timeout-ms` (default 5000). The derived row leaves `timeoutSeconds` and `maxTimeoutSeconds` empty; for `api-operation` rows the validator and the engine read the chain above instead (amending spec p3/02 C3 and p3/03 C8). A save is refused above the current `apis.call.max-timeout-seconds`, and a call clamps to the setting's current value, so lowering it applies at once. The step job's lease (spec p3/01) exceeds the largest allowed task timeout. | yes | Prod: p95 654 ms, max 1.9 s |
| C9 | **Idempotency.** Every call of an operation whose method is `POST` or `PATCH`, or that sets `idempotencyKey: true`, carries an `Idempotency-Key`. Its value is the visit's call id (spec p3/10 C3) for the first attempt, for a crash resume, and for a Retry that follows an attempt **without a definite answer** (`States.Timeout`, `Api.Unreachable`): the API may have done it, so the repeat must be recognizable (draft-ietf-httpapi-idempotency-key-header). A Retry that follows a **definite answer** (`Api.ServerError`, `Api.RateLimited`) uses the UUIDv5 of the call id and the attempt number, as spec p4/04 C4 does, because an API that stores answers by key would replay the failure forever. New for the next visit and for each map item. The derived row's `idempotent` is `true` for `GET`, `HEAD`, `PUT` and `DELETE`, and for `POST` and `PATCH` only when the operation sets `idempotencyKey: true` (the API honours the header). Core keeps no replay cache: a step's answer commits with the step (spec p3/03 C4), so only a crash between answer and commit sends again, with the same key. | yes (the header) | R8. The step's call id is the key. Keeping it after a lost answer and changing it after a definite one is the one rule that neither repeats an effect nor replays a stored failure |
| C10 | **The answer becomes the result** `{status, headers, body}`:<br>- `status` is in the operation's `acceptStatuses` (default `["2XX"]`; entries are exact codes or `1XX`–`5XX` classes, e.g. `["2XX", 404]` lets a flow branch on `$.result.status`), else C11's error;<br>- `headers`: only the names the operation lists in `response.headers` (lower case; `set-cookie` refused on save), each the joined value;<br>- `body`: parsed JSON when the `Content-Type` is `application/json` or `*/*+json`; a string when it is `text/*` (UTF-8; invalid UTF-8 is `Api.InvalidResponse`); `null` for an empty body; any other media type, or JSON that does not parse, is `Api.InvalidResponse`. The body is at most `apis.call.max-response-bytes` (default 1 MiB), else `Api.ResponseTooLarge`; a truncated body is never returned.<br>The operation's `response.schema` is documentation for the designer and the `outputSchema`; core does not check an outside answer against it. Reshaping is the task's `resultSelector` and `resultPath` (spec p3/02); the result counts toward `flows.run.max-state-bytes` (`States.ResultTooLarge`). | yes | R7, R9. Today an answer over 50,000 characters was cut and returned anyway, and `responseMapping` ran a second templating language. Prod: 0 steps used `responseMapping` |
| C11 | **Error names** (the derived row's `errors`, catchable, spec p3/03 C6): `Api.ClientError` (a `4xx` not accepted, except `429`), `Api.RateLimited` (`429`), `Api.ServerError` (a `5xx` not accepted), `Api.UnexpectedStatus` (a `1xx` or `3xx` not accepted), `Api.Unreachable` (no address, no connection, TLS failure), `Api.DestinationBlocked` (the host is no longer approved, or `kn-egress` refused it), `Api.CredentialUnavailable` (the capability refused: missing, inactive, no secret, wrong type, binding mismatch, cannot open; `cause` names which of these), `Api.ResponseTooLarge`, `Api.InvalidResponse`, `Api.BudgetExceeded` (C13). A deadline is the engine's `States.Timeout`. `cause` is the status code or the reason: never a URL, a query, a header value or the answer's text. **Default retry** for an `idempotent` row: `[{errorEquals: ["Api.ServerError", "Api.RateLimited", "Api.Unreachable", "States.Timeout"], maxRetries: 2, intervalSeconds: 2, backoffRate: 2}]`; none for a row that is not idempotent. An operation may set its own `retry`, and a task's `retry` overrides both. | yes | R6. Today a `4xx` text quoted up to 50,000 characters of the answer into the error |
| C12 | **No secret anywhere.** Before the answer becomes the result, core redacts over the parsed value (every string member and every object key, or the text body) and each kept header value: every occurrence of an injected value (the key, the prefixed key, the bearer token, the password, the `Basic` token) in its raw form, its JSON-escaped form, its percent-encoded forms (RFC 3986 and form encoding) and its base64 form is replaced with `[REDACTED]`. The `basic-auth` username alone is not redacted (a common word would mangle answers); secrets under 8 bytes are refused on save (C6). The request URL is never part of the result, a step snapshot, an error, a log line, a metric or a span. The span `api.call` carries `kn.api`, `kn.api.operation`, `http.request.method`, `http.response.status_code` and `server.address` only. The metric is `kn_api_calls_total{outcome}` (`ok` or the error name) with the duration histogram `kn_api_call_duration_seconds`. kn-telemetry pins the `reqwest`, `hyper` and `hyper_util` log targets at `warn` or above whatever the live filter says, since their debug records carry the URL. | no | R3. The moving tenant sends its key in the query, so the URL itself is secret |
| C13 | **A tenant call budget**, `apis.call.max-per-minute` (tenant tier setting, default 3000, 1–100000), counted in one row per tenant (`api_call_budget`, a fixed one-minute window under the row's lock in its own short `TenantTx` bounded by the pool's statement timeout), the pattern of the credential-test budget (spec p3/05 C15), so every pod shares it. A call past it does not fail: the step's job is re-queued for the next minute, holding no worker and spending neither a retry attempt nor a job attempt, and the time counts toward the run's timeout, not the task's. A step deferred `apis.call.max-deferrals` times (default 10) fails `Api.BudgetExceeded`. | yes | Outbound calls are budgeted per tenant (spec p3/05 C15). Prod peak is 500 a minute, so the default never defers the moving tenant |
| C14 | **Limits are settings and quotas** (rule 1), seeded by core's package: `apis.call.default-timeout-seconds` (1–300, default 30), `apis.call.max-timeout-seconds` (1–300, default 120), `apis.call.connect-timeout-ms` (100–30000, default 5000), `apis.call.max-request-bytes` (1 KiB–8 MiB, default 256 KiB), `apis.call.max-response-bytes` (1 KiB–8 MiB, default 1 MiB), `apis.max-operations` (1–1000, default 100), `apis.call.private-hosts` (guard, default `[]`), all platform; `apis.call.max-per-minute` and `apis.call.max-deferrals` (tenant tier); the count quotas `quota.apis` (default 50) and `quota.egress-hosts` (default 20). | yes | Rule 1 |

### Who may do what

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Three roles, three permissions.** `MANAGE_EGRESS` approves hosts (C2); `MANAGE_CREDENTIALS` binds a secret to a base URL (spec p3/05 C9); `MANAGE_WORKFLOWS` writes APIs and flows (C1). A flow author can call only an approved host, and only with a credential already bound to that API's base URL. A write that adds an `egress-hosts` item or changes its `host` or `port` on a PAT (`amr=pat`, or no `amr`) needs PAT consent, as a destructive step does: `403 DESTRUCTIVE_NEEDS_SESSION` unless `config.apply.destructive-by-pat` allows it (spec p2/31 R49, spec p3/05 C10). **This amends spec p2/31 R18**: a plan step that creates an `egress-hosts` item or changes its `host` or `port` is destructive, so a PAT's apply, a sandbox refresh (spec p6/03) and a CI rollout of a git-backed tree need the same consent. Deleting one is allowed on a PAT: it only narrows. The call itself checks no permission of the run's actor: the flow author chose to make it, as for `notify.email` (spec p3/10). | yes | A stolen flow author's PAT cannot open a new destination |
| C16 | **Pages are seeded views** (spec p3 design call 8): `core.apis` (`/setup/apis`, `setupCategory: automation`, permission `VIEW_SETUP`), a `kn.setup-tabs` view: **APIs** (list, detail with the operations, form) and **Approved hosts** (list, form; its write buttons follow `MANAGE_EGRESS`). The credential form gains the three types through the type catalog's schemas (spec p3/05 R2). The designer lists api tools under the `api` category like any tool and renders their parameters with the generic JSON Schema form. No kn-shell code. | yes | ROADMAP: admin UI is metadata |
| C17 | **Audit.** `egress-host.approved` and `egress-host.removed` are security `event-types` rows (spec p2/11), with the host, port and actor; an `apis` write is a config change in the config audit like any other. | yes | Opening a destination is a security act |

### Platform pieces

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **`kn-egress` changes** (kn-sdk-rust, a security path): `Request`'s `Debug` shows scheme, host, port and path only, never the query; `Request::secret_header(name, value)` adds a header marked sensitive; `Request::query_pair_secret(name, value)` appends a query parameter that `Debug` and every error leave out; the secret is held as a `Secret` and joined into the URL only when the request is handed to reqwest, and the built request is dropped right after `send`. `EgressError` already holds no URL. | no | The API key may be in the query |
| C19 | **`core.flows.http-callout` is merged here.** A raw call is an API with one operation. Its row becomes `drop` with the note "done by p6/10" when this slice is built. | — | One outbound tool, one egress and credential path (`README.md` → Cut or merged) |
| C20 | **The echo API stand-in.** The test stacks' `github-stand-in` gains a second host name `api.stand-in.test` (a SAN of its test leaf certificate) whose HTTPS listener serves `/echo/**`: it answers `{method, path, query, headers, body}` of the request as JSON, the status given by the query parameter `status` (default 200; with `failTimes=n`, only for the first `n` requests of a tag, then 200), after `delayMs` (≤ 60000), `Content-Type` from `type` (`json`, `text`, `binary`), `size` bytes of padding when asked, and `redirect` as a `302`. It records each request, query and headers included, on its admin API (`GET /_admin/echo/requests?tag=…`, filtered by an `X-Acc-Tag` header the case sets), so a case reads what was actually sent. The test overlays put `api.stand-in.test:443` in `apis.call.private-hosts` (not `net.egress.allowed-hosts`) and map the name to the stand-in. A third name, `api-private.stand-in.test`, also a SAN of the certificate, maps to the same stand-in and is in neither list, so its private address stays blocked; a regression would show as a recorded request, not a TLS failure. | no | Design call 11: no case reaches the internet; one pinned stand-in, already in every test stack |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `raw` mode's whole URL from the run state | A value of the state could pick any host. The host is the API's, approved; the state fills path and query only (C5). The moving tenant's 12 steps become operations of one API at its Phase 7 move | prod: 12 active steps, 1 host, 1 path shape |
| `credentialRef` from the run state | A capability chooses its credential from the consumer's own row (spec p3/05 C13). The moving tenant names 1 credential | prod: 12 active steps, 1 credential |
| `${…}` templates and `=` JSONata in parameters; `responseMapping` | spec p3/02 C2's `.$` queries; `resultSelector` reshapes the result | prod: 0 `responseMapping`, 0 expressions |
| The replay cache `api_call_idempotency` and its TTL | The answer commits with the step (C9); the header carries the key upstream | 633 rows, none in the tenant due to move |
| Plain `http`, and private or in-cluster destinations | `kn-egress` sends `https` to public addresses only; only the platform's `apis.call.private-hosts` reaches a listed private host for API calls | prod: 5 active steps in a tenant not due to move |
| Following redirects | The host is fixed by an approved API (C7) | `CallApiActionHandler.java:57-62` |
| `OPTIONS` | No step used it | prod: methods `GET` and `POST` only |
| OAuth 2.0 credential types for calls | 0 `CALL_API` steps use one; a `credential-types` entry and a refresh job type when a tenant needs it | `README.md` → Not in Phase 6 |
| `custom` credential type | no consumer; a typed entry joins with its consumer | spec p3/05 §4 |
| A per-credential list of the APIs that may use it | every author of the tenant's flows may name any credential bound to the API's base URL, as today any could name any credential; a `consumers` list when a tenant keeps read and admin keys for one host | prod: 1 credential per host |
| The API spec library: import inline or by URL, validate, browse, raw document, operation search, delete | `external-data.api-specs` stays `later` (§5 Q1): 1 tenant, not due to move, and no flow step names a spec. When built, an import converts an OpenAPI document into an `apis` item | prod: 2 specs, 346 operations, 0 operation-mode steps; W `controller/ApiSpecController.java`, W `service/api/ApiSpecService.java` |
| Materializing a collection from an operation; the MCP admin tools for specs | `later` rows, 0 use | `README.md` → Not in Phase 6 |
| Truncated bodies returned as results | A truncated JSON body is not data; `Api.ResponseTooLarge` instead (C10) | `CallApiActionHandler.java:494-504` |

## 5. Open questions

Q1 and Q2 are decided as recommended (Craig, 2026-11-19: "Yes, as recommended").
`external-data.api-specs` stays `later`. Hosts are approved by the tenant admin through
`MANAGE_EGRESS`.

- **Q1. OpenAPI import: `later`?** No tenant due to move has an API spec, and no flow step in prod
  names one. *Recommendation:* yes. `external-data.api-specs` stays `later`. This slice's `apis`
  item is the shape an import would produce, so the import is one later slice (a converter and its
  page) when a tenant needs it.
- **Q2. Who approves hosts: the tenant's own admin?** *Recommendation:* the tenant admin, through
  the new permission `MANAGE_EGRESS` (C2), granted to System Administrator by default. The platform
  keeps its own floor: `https` only, port 443, no private address. The alternative is that the
  platform operator approves each tenant host, which puts every new integration on your desk.

## 6. Test map

### Black-box (`acceptance/automation/tests/api-operations.spec.ts`, `forSlice('p6/10')`)

Environment: support/api.ts and support/apis.ts (`API_STAND_IN_URL`, the stand-in's admin API;
`API_STAND_IN_HOST`, default `api.stand-in.test`; `API_STAND_IN_PRIVATE_HOST`, default
`api-private.stand-in.test`; `ADMIN_PAT` for the PAT case).

| Rule | Test |
|---|---|
| C2, C15 | `approved hosts › an approved host needs MANAGE_EGRESS` |
| C2 | `approved hosts › an IP literal or a wildcard is refused` |
| C2 | `approved hosts › a port outside the platform's allowed ports is refused` |
| C2 | `approved hosts › a host an API uses cannot be deleted` |
| C15 | `approved hosts › a PAT cannot approve a host` |
| C1 | `apis › an API on a host that is not approved is refused` |
| C1 | `apis › a plain http base URL is refused` |
| C1, C6 | `apis › a credential bound to another base URL is refused` |
| C1, C6 | `apis › a credential of another type is refused` |
| R11, C1 | `apis › an unknown method is refused` |
| C5 | `apis › a denied header is refused` |
| C5 | `apis › a path template with a dot segment is refused` |
| C6, C12 | `apis › a secret shorter than 8 bytes is refused` |
| C1 | `apis › a member can neither read nor write APIs` |
| C3 | `api tools › each operation is a flow tool` |
| C3 | `api tools › an api tool cannot be written` |
| C3 | `api tools › removing an operation a flow uses is refused` |
| R1, R10, C4, C5 | `calls › a launched flow calls an operation with path, query and headers from $.input` |
| R13, C4, C9 | `calls › a map calls once per item from $.item, each with its own key` |
| R1, C5 | `calls › a POST sends the JSON body` |
| C5 | `calls › a path value is one encoded segment` |
| C5 | `calls › a dot-segment path value fails ParametersInvalid and sends nothing` |
| C5 | `calls › a Host header from state fails ParametersInvalid and sends nothing` |
| R2, C6 | `credentials › an API key in the query reaches the API and nowhere else` |
| R2, C6 | `credentials › an API key header with its prefix` |
| R2, C6 | `credentials › a bearer token` |
| R2, C6 | `credentials › basic auth` |
| R3, C12 | `credentials › an echoed secret is redacted from the result and the step log` |
| C12 | `credentials › an escaped or encoded echo of the secret is redacted` |
| C6, C11 | `credentials › an inactive credential is CredentialUnavailable and nothing is sent` |
| R6, C11 | `answers › a 404 is Api.ClientError and Catch takes it` |
| C10 | `answers › an accepted 404 is a result` |
| R6, C11 | `answers › a 503 is retried by default on a GET and the run succeeds` |
| C9, C11 | `answers › a POST is not retried by default` |
| C9 | `answers › a POST retried after a 503 carries a new Idempotency-Key per attempt` |
| C11 | `answers › a 429 is Api.RateLimited` |
| C7, C11 | `answers › a redirect is not followed` |
| R7, C10 | `answers › a text answer is a string and binary is InvalidResponse` |
| R5, C10 | `answers › an answer over the cap is ResponseTooLarge` |
| R5, C8 | `answers › a slow answer times out at the task's timeout` |
| R4, C2, C7, C11 | `answers › an approved host that resolves to a private address is DestinationBlocked` |
| C10 | `answers › only the listed response headers are kept` |
| R12 | `isolation › another tenant cannot see this tenant's APIs or hosts` |
| R12, C1 | `isolation › another tenant's credential is a reference error` |
| C16 | `the APIs page is a seeded view for MANAGE_WORKFLOWS` |
| C3 | `a flow naming an unknown api tool is refused with FLOW_TOOL_UNKNOWN` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| R4, C7 | `kn_core::api_calls::tests::private_addresses_stay_blocked_under_an_approved_host` (a host approved by the tenant that resolves to `10.0.0.1` is refused) | kn-core |
| C7 | `kn_core::api_calls::tests::the_host_is_checked_again_at_call_time` | kn-core |
| C5 | `kn_core::api_calls::request::tests::path_values_are_one_segment`, `::dot_segments_are_refused`, `::query_arrays_repeat_the_name`, `::query_order_is_declared_order`, `::header_values_refuse_crlf` | kn-core |
| C5 | `core_metadata::apis::tests::denied_headers_are_refused_case_insensitively`, `::the_api_keys_own_header_is_denied` | kn-core |
| C1 | `core_metadata::apis::tests::base_url_is_normalized`, `::userinfo_query_and_fragment_are_refused` | kn-core |
| C3 | `core_metadata::apis::tests::derived_tools_follow_the_item` (create, rename an operation, remove one), `::derived_rows_are_not_in_the_tree`, `::package_keys_starting_api_are_refused` | kn-core |
| C3 | `kn_core::authz_it::apis::derived_rows_refuse_every_write` | kn-core |
| C3, rule 3 | `kn_core::authz_it::apis::a_second_pod_sees_a_new_operation_after_config_changed` | kn-core |
| C4 | `core_flow_runs::tests::api_tool_parameters_read_input_and_item` (the pitfall: `$.input.<key>` at top level, `$.item` in a map, `$.url` fails `States.PathNotFound`) | kn-core |
| C6 | `core_vault::capabilities::tests::api_operation_opens_only_the_apis_credential`, `::binding_mismatch_is_refused`, `::inactive_and_unset_are_unavailable` | kn-core |
| C6 | `core_vault::types::tests::api_key_basic_bearer_schemas` (the three entries, `basic-auth` refuses `:` in a username) | kn-core |
| C6 | `kn_core::api_calls::tests::credential_is_read_per_call_and_dropped` | kn-core |
| C8 | `kn_core::api_calls::tests::timeout_order_task_operation_api_setting`, `::outer_timer_fires_when_egress_hangs` | kn-core |
| C9 | `kn_core::api_calls::tests::idempotency_key_is_kept_after_a_lost_answer`, `::a_crash_resume_sends_the_same_key`, `::get_sends_no_key` | kn-core |
| C10 | `kn_core::api_calls::response::tests::accept_statuses_classes_and_codes`, `::media_types`, `::invalid_utf8_is_invalid_response`, `::over_cap_is_too_large` | kn-core |
| C11 | `kn_core::api_calls::tests::status_to_error_name`, `::default_retry_only_when_idempotent`, `::cause_never_holds_url_or_body` | kn-core |
| R3, C12 | `kn_core::api_calls::tests::every_injected_value_is_redacted` (key, prefixed key, bearer token, password, Basic token; in body strings, keys and kept headers), `::the_url_is_in_no_log_span_or_error` (a log and span capture) | kn-core |
| C13 | `kn_core::api_calls::tests::over_budget_defers_without_an_attempt`, `::too_many_deferrals_fail_budget_exceeded` | kn-core |
| C14 | `core_settings::seed::tests::api_settings_and_quotas_are_seeded` | kn-core |
| C15 | `kn_core::authz_it::apis::egress_hosts_need_manage_egress`, `::a_pat_adds_a_host_only_with_consent`, `::a_pat_may_delete_a_host` | kn-core |
| C17 | `kn_core::authz_it::apis::approving_and_removing_a_host_are_audited` | kn-core |
| C18 | `kn_egress::tests::debug_omits_the_query`, `::secret_query_pairs_are_sent_and_never_shown`, `::secret_headers_are_sensitive` | kn-sdk-rust |
| C20 | `github-stand-in/test/echo.test.mjs` (status, delay, type, size, redirect, recording) | github-stand-in |
| C2, C7 | `kn_core::api_calls::tests::net_egress_allowed_hosts_do_not_open_api_calls` (a host in `net.egress.allowed-hosts` and not in `apis.call.private-hosts` resolving to `10.0.0.1` is refused) | kn-core |
| C2 | `core_metadata::egress_hosts::tests::host_grammar` (`203.0.113.7`, `0x7f.1`, `a.1`, `*.x.com`, a trailing dot refused; WHATWG vectors) | kn-core |
| C3 | `core_metadata::apis::tests::longest_tool_key_fits` (a 40-character name and a 50-character key give 95) | kn-core |
| C3, C15 | `kn_core::authz_it::apis::a_plan_adding_an_egress_host_is_destructive`, `::a_pat_apply_adding_a_host_needs_consent` | kn-core |
| C3 | `kn_core::authz_it::apis::a_tree_with_an_api_and_its_flow_applies_in_one_plan` | kn-core |
| C3, C7, rule 3 | `kn_core::authz_it::apis::a_second_pod_refuses_a_removed_host_after_config_changed` | kn-core |
| C5 | `kn_core::api_calls::request::tests::template_dot_segments_are_refused` (`.`, `..`, `%2e`, `%2E%2e`, `%2f`, empty), `::built_url_stays_under_base_url` | kn-core |
| C5 | `kn_core::api_calls::request::tests::derived_input_schema_refuses_undeclared_members`, `::denied_header_from_state_is_parameters_invalid`, `::credential_header_and_query_names_are_refused_at_call_time` | kn-core |
| C6 | `core_vault::types::tests::api_key_in_and_name_are_binding`, `::api_key_name_on_the_deny_list_is_refused`, `::short_secrets_are_refused` | kn-core |
| C8 | `core_flows::validate::tests::api_rows_read_the_timeout_chain`, `kn_core::api_calls::tests::timeout_is_clamped_to_the_current_max`, `core_jobs::tests::lease_exceeds_the_largest_task_timeout` | kn-core |
| C9 | `kn_core::api_calls::tests::a_retry_after_a_definite_answer_takes_a_new_key` | kn-core |
| C12 | `kn_core::api_calls::tests::redaction_covers_escaped_percent_and_base64_forms`, `::keys_are_redacted`, `::the_username_alone_is_kept` | kn-core |
| C12 | `kn_telemetry::tests::http_client_targets_stay_at_warn` (under `RUST_LOG=trace`, no record carries the URL) | kn-sdk-rust |
| C13 | `kn_core::authz_it::apis::the_budget_holds_across_two_workers`, `kn_core::api_calls::tests::a_deferral_spends_no_job_attempt` | kn-core |
| C16 | `kn_core::authz_it::apis::the_apis_view_needs_manage_workflows` | kn-core |
| C1, C2 | the metadata-contract round trip for `apis` and `egress-hosts` | `acceptance/metadata-contract/` (by rule) |

### As built (2026-11-22)

What the code does where the text above leaves room or says otherwise. Each line is a design call
made while building; the rules it touches are named.

- **C2, C20: the stand-in's names.** A single-label name (`api-stand-in`) fails C2's host grammar
  (at least two labels), so the stand-in's echo host is `api.stand-in.test` and the private one
  `api-private.stand-in.test` (`.test` is RFC 6761's). The certificates (`github-stand-in/gen-certs.sh`),
  the compose overlays and the acceptance defaults use them. The test CA's name constraint lists
  both, so the CA bundle `compose/test-ca-bundle.test-only.pem` is rebuilt; the stand-in image is
  pinned by digest, so the stacks take the new certificates once the image is re-pinned.
- **C15: a PAT's delete of a host.** The text allows it. Every config delete on a PAT already asks
  spec p2/31 R49's consent (core-authz `PatConsent`), and making one type the exception would be a
  special case in a generic rule, so a PAT's delete of an `egress-hosts` item asks it too. Only
  the add and the `host`/`port` change are new (`EgressHostConsent`); the plan step that adds a
  host is destructive (core-config `plan::opens_egress`). Test
  `authz_it::apis::a_pat_may_delete_a_host` checks the consent both ways.
- **C1, C15: who reads `apis`.** A credential's `name` and `properties` are read by the checks
  over the `apis` items that name it (the reference guard, the binding check). Under spec p2/24's
  closure a field read by a check over a collection the caller cannot read is read-only, so a
  `MANAGE_CREDENTIALS` holder without `VIEW_SETUP` could not create any credential. `apis`'
  `readPermission` therefore adds `MANAGE_CREDENTIALS`, as `oidc-providers`' does for the same
  reason. The other way round, an author who names a credential reads it (its type and binding,
  never its secret), so naming one needs `VIEW_CREDENTIALS` besides `MANAGE_WORKFLOWS`, as an
  `oidc-providers` writer needs; an API without a credential needs `MANAGE_WORKFLOWS` only. Test
  `authz_it::apis::three_roles_each_write_their_own_part`.
- **C15: a delegated caller never writes `apis`.** `MANAGE_WORKFLOWS` is delegation-grantable
  (kn-mcp asks for it, spec p5/15 C1), and an `apis` item names where a tenant's data goes out.
  Who may send data out is a person's decision (`MANAGE_EGRESS` is not delegation-grantable), and
  spec p5/15 C1's list is the consent's meaning, so `apis` joins `setting-values` in core-authz
  `delegated::REFUSED_TYPES`: the record gate refuses it, a config plan reports its steps
  `unwritable` (`delegated`), and the types list serves it `writable: false`. An agent may still
  write a flow that calls an existing API, saved inactive (spec p5/15 C9). Tests
  `core_authz::delegated::tests::one_refused_types_constant` and kn-core
  `tests::config_types_opened_by_kn_mcps_grants`.
- **C5, C6: the deny list** is core-vault's `headers` (`DENIED_HEADERS`, `DENIED_HEADER_PREFIXES`,
  `header_denied`), shared by the `apis` validator, the request builder and the `api-key` type's
  `name` check (`422 headerNotAllowed` at `/name`). It also holds `Forwarded`.
- **C6: `api-key`'s `in`** is a `pattern` (`^(header|query)$`), not an `enum`: the vault's member
  keyword subset (spec p3/05) has no `enum`. A secret's 8-byte minimum counts characters
  (`minLength`), which for the ASCII secrets APIs issue is the same.
- **C6: where the capability lives.** The checks are core-vault's
  `capabilities::flows_api_operation` (missing, wrong type, inactive, binding mismatch, no secret,
  in that order); the read is kn-core's `vault::api_operation::Reader` (its own `TenantTx`, the
  read window and `lastUsedAt`, refusals counted and never audited).
- **C11: causes.** `Api.Unreachable` carries `no-address`, `connect` or `tls`;
  `Api.DestinationBlocked` `not-approved` or `blocked`; `Api.InvalidResponse` `content-encoding`,
  `media-type`, `not-utf8`, `not-json` or `header-value`; `Api.ResponseTooLarge` `too-large`;
  `Api.BudgetExceeded` `budget`; `Api.CredentialUnavailable` the capability's reason (`missing`,
  `inactive`, `no-secret`, `wrong-type`, `binding-mismatch`, `cannot-open`). kn-egress's own
  timeout is `States.Timeout`, like the engine's outer timer.
- **C7: the resolver.** The api tools' `kn-egress` client resolves through the process's resolver
  seam (`Wiring.module_lookup`, the system's in production), without `NeverLocal`: the policy
  (`apis.call.private-hosts` and `net.egress.denied-cidrs`) decides every address.
- **C8: test locations.** The save rule's chain is `core_metadata::flows::tests::api_rows_read_the_timeout_chain`
  (the flow save rules live there, not in `core_flows::validate`); the lease bound is
  `core_flow_runs::engine::tests::lease_exceeds_the_largest_task_timeout` (the step job's timeout
  is the flow engine's, not core-jobs').
- **C13, C14: metrics and quotas.** The metrics are the OTel instruments `kn.api.calls` (label
  `outcome`, with `deferred` besides the call outcomes) and `kn.api.call.duration` (seconds),
  exported as `kn_api_calls_total` and `kn_api_call_duration_seconds`. `quota.apis` and
  `quota.egress-hosts` allow the scopes platform, tier and tenant, as every quota does.
- **§7: contracts.** Besides the two config type schemas, kn-protocol holds
  `schemas/flows/api-operations.v1` (an operation), `api-tool-io.v1` (the derived row's input and
  output) and its vectors. `/api/apis` and `/api/egress-hosts` are the generic config resources,
  described by `schemas/config/types/*`: no per-type OpenAPI file.
- **§6: DB tests through the process.** `kn_core::api_calls::tests::process::*` run the
  `authz_it::apis::bodies` cases: a local HTTPS API on the test certificate's `stand-in.test`,
  reached through the resolver seam. A crash resume is a step job whose lease ran out
  (`a_crash_resume_sends_the_same_key`). The two "second pod" tests start a second core process
  on the same database and NATS; approvals are never held in memory, so the removed-host case
  deletes the row behind both pods.

## 7. Contracts touched

- **P `schemas/config/types/apis.v1.schema.json`** (new) with Annex A's operation shape;
  **`egress-hosts.v1.schema.json`** (new).
- **P `schemas/config/types/flow-tools.v1.schema.json`** and `schemas/catalogs/flow-tools.v1.schema.json`:
  `api-operation` no longer reserved; members `api` and `operation`, required with that kind and
  refused with any other; the description of derived rows.
- **P `schemas/flows/api-tool-io.v1.schema.json`** (new): Annex B, the generator's input and output
  schemas, with vectors (`api-tool-io-vectors.json`: an operation in, the derived row out).
- **`credential-types` entries** `api-key`, `basic-auth`, `bearer-token` in core's package
  (`kn-core/metadata/system/…`), each `propertiesSchema` and `secretSchema`.
- **`permissions`**: `MANAGE_EGRESS` in core's package, granted to System Administrator.
- **`setting-definitions`** and quotas of C14; **`event-types`** of C17.
- **`errors.yaml`**: constraint codes `egressHostNotApproved`, `credentialBindingMismatch`,
  `portNotAllowed`, `headerNotAllowed`, `derivedRow`; the flow error names of C11.
- **P `openapi/core/`**: `/api/apis` and `/api/egress-hosts` (generic config resources, JSON:API).
- **`ui-views`**: `core.apis` (C16), its `ui-routes` row and `ui-messages` copy.
- **github-stand-in**: the echo API and admin route of C20; the test certificate's new SAN.

### Security paths

Added to `.github/security-paths.yaml` by the code PR that adds the files (`scripts/codeowners.py`
refuses an entry that matches no file), each with `spec: p6/10`:

| Path | Reason |
|---|---|
| `/kn-core/crates/kn-core/src/api_calls.rs`, `/kn-core/crates/kn-core/src/api_calls/` | the api tool's handler: request building, the approved-host check, credential injection, redaction, the budget; it sends tenant data to an outside host with a vault secret |
| `/kn-core/crates/core-metadata/src/apis.rs`, `/kn-core/crates/core-metadata/src/egress_hosts.rs` | the `apis` and `egress-hosts` checks: approved host, binding equality, denied headers, derived tool rows |

| `/kn-core/metadata/system/records/credential-types.json`, `/kn-core/metadata/system/records/permissions.json`, `/kn-core/metadata/system/records/profile-system-permissions.json`, `/kn-core/metadata/system/platform/setting-definitions.json` | the package files that hold the three credential types, `MANAGE_EGRESS` and who holds it, and the `apis.call.*` guards (`apis.call.private-hosts` opens private addresses): a change to any of them widens what a call may reach or send |

Already listed: `core-vault` (the types and the capability), `kn-egress`, `core-authz`. If a
listed package file is already covered by another entry, the code PR adds `p6/10` to that entry's
reason instead.

## 8. Docs to update

- `kn-core/CLAUDE.md` and its `.claude/docs/`: the api tool, the three roles, the capability, the
  settings.
- kn-sdk-rust `CLAUDE.md`: the `kn-egress` row (secret query pairs and headers).
- `specs/p3/05-credentials-vault.md` §4: the three types joined, in p6/10. `specs/p3/02-flow-definitions.md`
  C10: an amendment line for `api-operation` rows (derived, not tenant-written); C3: the timeout
  chain of `api-operation` rows (C8). `specs/p3/03-flow-runs.md` C8: the same amendment.
- `specs/p2/31-plan-apply.md` R18: an `egress-hosts` create or `host`/`port` change is a destructive step (C15).
- `specs/p6/README.md`: row 10's Spec column; this status line.
- Inventory: `external-data.call-api` `port`, Phase 6, `kn-core`, reviewed; its note names this
  spec and the test file; green when its gate group passes. `core.flows.http-callout` notes the
  merge (C19).
- `acceptance/automation/README.md`: the file, its environment and its inventory rows.
- `github-stand-in/README.md`: the echo API.

## 9. Review dispositions

Reviewer bot on kelta-io/kn-dev#698 (review of `813ebdea`). Every finding is accepted.

| # | Finding | Disposition |
|---|---|---|
| B1 | Using `net.egress.allowed-hosts` as the call's allowed hosts lets a tenant reach a private host the operator listed for another consumer | Accepted. The call's policy takes `apis.call.private-hosts` only (C2, C7, C14, C20, §4); test `net_egress_allowed_hosts_do_not_open_api_calls` |
| B2 | Adding a host through a plan, a sandbox refresh or a CI rollout skipped PAT consent | Accepted. C15 amends spec p2/31 R18: such a step is destructive; C3 states both types are in the tree and bundles; tests `a_plan_adding_an_egress_host_is_destructive`, `a_pat_apply_adding_a_host_needs_consent` |
| B3 | `headers.$` from state could set `Host` or `Authorization`; undeclared members passed | Accepted. Annex B forces `additionalProperties: false`; C5 checks names again at call time, the credential's header and query names included; acceptance case with `Host` |
| B4 | Exact-match redaction misses escaped, encoded and base64 echoes; the username alone mangles answers | Accepted. C12 redacts over the parsed value in raw, JSON-escaped, percent and base64 forms, keys included; the username alone is kept; C6 refuses secrets under 8 bytes; acceptance canary |
| B5 | `callDefinition` always added an unreachable `Caught` state, so every flow failed validation; the unknown-tool case named no code | Accepted. The helper adds `Caught` only with a `catch`; C3 names `422 FLOW_TOOL_UNKNOWN` and its pointer |
| S1 | Literal template segments could hold `..` or encoded dots | Accepted. C5 refuses them on save and checks the built URL stays under `baseUrl` |
| S2 | Changing an API key's `in` or `name` moved the secret without consent | Accepted. Both bind the secret (C6); a deny-listed header `name` is refused |
| S3 | A 63-character name and key overflow `flow-tools`' 100-character key | Accepted. Name ≤ 40, key ≤ 50 (C1, C3, Annex A); test `longest_tool_key_fits` |
| S4 | A plan with a new API and its flow could not validate the flow | Accepted. C3: planned rows derived in memory, step order egress-hosts → credentials → apis → flows; test |
| S5 | The derived rows' broadcast and the call's reads were unstated | Accepted. C3 enqueues `ConfigChanged` for both types; C7 reads in the step's `TenantTx`; test |
| S6 | Empty `timeoutSeconds` on the row conflicted with spec p3/02 C3 and p3/03 C8 | Accepted. C8 amends both, refuses above the max on save, clamps at call time, and bounds the job lease |
| S7 | One key across retries replays a stored 5xx forever | Accepted. C9 keeps the key only after no answer; a definite answer takes p4/04's UUIDv5 per attempt; acceptance case updated |
| S8 | reqwest and hyper debug logs print the URL with the key | Accepted. C12 pins those targets at `warn`; test under `RUST_LOG=trace` |
| S9 | The budget's store was unstated | Accepted. C13: one row per tenant under its lock, as the credential-test budget; a deferral spends no job attempt; tests |
| S10 | Missing tests: another tenant's credential, the view, the plan and PAT path; error order unstated | Accepted. C1 names `400 reference` first; cases and tests added (§6) |
| S11 | The package files that define the types, the permission and the guards were not security paths | Accepted. Listed in §7 → Security paths |
| N1 | "No IP literal" needs a parser, not a regex | Accepted. C2 uses the WHATWG host parser; test `host_grammar` |
| N2 | C7's recheck named an impossible case (delete is `409`) | Accepted. C7 names the real cases: a port edit and a plan that slips past the graph |
| N3 | Encoding and content headers were missing from the deny list | Accepted. C5 adds them and sends `identity`; C7 makes another encoding `Api.InvalidResponse` |
| N4 | Whether any author may name any bound credential was unstated | Accepted. C6 states it; §4 lists a per-credential consumers list as not ported |
| N5 | `api-private.stand-in.test` without a SAN would fail on TLS, hiding a regression | Accepted. C20 adds the SAN |
| N6 | README row 10's text predates the spec | Accepted. Rewritten |
| N7 | The secret query value lived in the URL string | Accepted. C18 holds it as a `Secret` until send and drops the request after |
| N8 | The timeout case measured wall time in the test | Accepted. The case measures from the run's and the step's times |

## Annex A — An operation (`apis.v1` `operations[]`)

```json
{
  "key": "get-detail",
  "displayName": "Get detail",
  "description": "One item by id.",
  "method": "GET",
  "path": "/items/{id}",
  "parameters": {
    "path":    { "type": "object", "required": ["id"], "properties": { "id": { "type": "integer" } } },
    "query":   { "type": "object", "properties": { "lang": { "type": "string" } } },
    "headers": { "type": "object", "properties": { "Accept-Language": { "type": "string" } } }
  },
  "body": null,
  "response": { "schema": { "type": "object" }, "headers": ["etag"] },
  "acceptStatuses": ["2XX"],
  "idempotencyKey": false,
  "timeoutSeconds": 10,
  "retry": null
}
```

- `key`: `^[a-z][a-z0-9-]{0,49}$`. `method`: `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`.
- `path`: starts with `/`, no `?` or `#`, each `{name}` (`^[A-Za-z_][A-Za-z0-9_]{0,62}$`) once;
  every placeholder is a required property of `parameters.path`, and `parameters.path` declares
  nothing else (`400 pathParameterMismatch`).
- `parameters.*`: JSON Schemas of spec p1/04's subset, objects of scalar properties (`query` also
  allows arrays of scalars). `headers` names are tokens and pass the deny list (C5).
- `body`: a JSON Schema, only with `POST`, `PUT`, `PATCH` (`400 bodyNotAllowed` otherwise).
- `response.headers`: lower-case names, `set-cookie` refused.
- `acceptStatuses`: integers 100–599 or `1XX`–`5XX`; default `["2XX"]`.
- `retry`: spec p3/02 C15's retriers, or `null` for C11's default.

## Annex B — The derived row's schemas

`inputSchema`: `{"type": "object", "additionalProperties": false, "properties": {...}, "required": [...]}`
with `path`, `query` and `headers` as the operation's `parameters.*` (each required when it has a
required member) and `body` as the operation's `body` (required when declared). The generator sets
`additionalProperties: false` on `path`, `query` and `headers` whatever the operation declares, so
a member the operation does not declare fails the task's input check (`States.ParametersInvalid`);
C5's call-time name checks still run.

`outputSchema`: `{"type": "object", "required": ["status", "headers", "body"], "properties":
{"status": {"type": "integer"}, "headers": {"type": "object", "additionalProperties": {"type":
"string"}}, "body": <response.schema, or {} when absent>}}`.
