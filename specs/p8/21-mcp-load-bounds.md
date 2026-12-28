# P8.21 — kn-mcp load bounds: a View opens once, and kn-mcp sheds load before memory runs out (security)

> **Status:** 🟡 Built (implementer, 2026-12-10); the two black-box cases are written and not yet
> run on a stack (§10). **Security slice**: the code PR touches kn-mcp's
> crates, kn-protocol's `modules/kn-mcp/`, kn-sdk-rust's `kn-module` router and
> `@kn/mcp-view`, so it waits for Craig's review (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/` (`transport.rs`, `catalog.rs`,
> `settings.rs`, `metrics.rs`), `kn-sdk-rust/` (`kn-module` `router.rs`), `kn-protocol/`
> (`modules/kn-mcp/package/module-settings.json`, a new
> `modules/kn-mcp/package/platform/setting-definitions.json`, `schemas/mcp/view-result.v1.schema.json`),
> `kn-sdk-web/` (`packages/mcp-view/src/app.tsx`, `host.ts`), `acceptance/`
> (`platform-modules/tests/mcp-view-ui.spec.ts`) · **Extractor session:** the session that adds
> this file · **Implementer session:** a different session
> **Reference:** none in today's Kelta. Amends p8/08 R11, R12 and R16a, and p5/14 C8 (one bound
> on a stateless endpoint).

## 0. Why now

kn-mcp was OOM-killed on staging twice in five days. Both times a single user's View caused it.
The evidence (Loki, Mimir and kube-state-metrics, 2026-12-10):

| When (UTC) | What happened |
|---|---|
| 2026-12-05 02:21–02:22 | One user's `POST /routes` calls to kn-mcp doubled every 10 s (4 → 8 → 16 → 32). kn-mcp (limit 512 MiB) was killed twice. |
| 2026-12-10 04:25:56–04:26:01 | One user's View had sent `view_request` calls in groups of 2–8. Then 214 `POST /routes` arrived in 4 s, all for the same user, and none was answered. kn-core served `GET /{slug}/api/collection-definitions` 197 times and `GET /{slug}/api/me/permissions` 98 times in that window: every call was rebuilding the whole catalog (75 collections) at once. kn-mcp was killed at 04:26:01. It was killed again at 04:26:12, 8 s after a restart that met a further ~90 calls. While kn-mcp was down, kn-core answered 234 × `503` and 14 × `502` on `POST /{slug}/modules/{*rest}`, and 3 jobs gave up with `MODULE_UNAVAILABLE`. |

Three causes combine:

1. **The View re-opens on every host context change** (`app.tsx`,
   `ui/notifications/host-context-changed` → `start()`), as p8/08 R11 says. It also sends
   `ui/notifications/size-changed` every time its height changes. A host that answers a size
   change with `host-context-changed` (new `containerDimensions`) makes the View re-open. Each
   re-open shows a loading height and then a loaded height, so one re-open can set off two more.
   That is the doubling seen on Dec 5, and the 214-call burst on Dec 10 fits it. A re-open
   disposes the old runtime, but relays already sent still run in kn-mcp to the end.
2. **kn-mcp has no bound on concurrent work.** Each call reads the caller's catalog afresh
   (p5/14 C8, p8/08 R16a) and holds every definition page as `serde_json::Value`. In addition,
   `read_definitions` keeps a second copy of each page (`page.clone()`, `catalog.rs`). With
   about 200 calls in flight, a few MB each is more than 512 MiB.
3. **kn-core's caps do not protect a module.** `modules.routes.max-in-flight-per-tenant` and
   `max-streams-per-tenant` (p4/06 C17) are 64 per kn-core replica. They are sized for kn-core
   and shared by every module of the tenant. Two replicas let 128 MCP streams from one tenant
   reach a single kn-mcp pod.

## 1. Scope

Inventory rows: `mcp.view-app` (amended: the View re-opens only for a change it uses, and bounds
its own relays), `mcp.transport` (amended: per-caller and per-process bounds).

The slice makes a View send each read once per open and open once per material change, and makes
kn-mcp refuse work it cannot hold instead of running out of memory. It adds a generic in-flight
mechanism to `kn-module`'s router that any module may configure. No gate suite moves.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | **Open once per material change.** The View starts a session (loads the core and opens a runtime) on its tool result, on the refresh control (p8/08 R12), and on `host-context-changed` only when one of these changed: `theme`, `locale`, `timeZone`, or the **size class** of the container width (`sizeClassOf`: compact < 600 ≤ regular < 840 ≤ wide). A host context change that changes none of these, such as a new height or a width within the same size class, updates the stored context and opens nothing. | p8/08 R11 (amended), `app.tsx` `host-context-changed` handler |
| R2 | **No overlapping opens.** While a start is loading the core, a further material change does not start a second load. It replaces the context the running start will use, or schedules one more start after it. Two runtimes never exist at once. The old runtime is disposed before the new one sends a read, and disposing aborts its pending bridge requests. | `app.tsx` `start()`: today the dispose happens after `await loadCore` |
| R3 | **One View, bounded relays.** One View has at most `limits.maxRelaysInFlight` `view_request` calls pending at once, counted across all of its sessions. The value comes from the `show_view` result (R9), and is 4 when the result has none. Further `http` effects wait in first-in, first-out order. A disposed runtime's waiting effects are dropped and never sent. | new; p2/46's `maxSourceConcurrency` bounds one session only |
| R4 | **Identical reads join.** An `http` `GET` whose path and ordered query equal those of a pending relay from the same View is not sent again. It gets the same answer (status, headers, body) when that relay settles. | new |
| R5 | **Back off when told to.** A relay answered `429` or `503`, whether as the tool result's `status` or as the host's error for the `tools/call` (the MCP transport's HTTP status), holds every new relay of the View until its `Retry-After` has passed: 1 s when absent, doubling on each consecutive refusal up to 30 s, and reset by any answered relay. The refused read is answered to the core as today (p8/08 R11: the status, or the failure `network`). The View never re-sends a relay by itself; re-reads stay the core's (`$retry`, p2/46 readmit). | new |
| R6 | **Per-caller bound in kn-mcp.** kn-mcp runs at most `max-in-flight-per-caller` requests at once for one caller (tenant id and user id of the route call's assertion), per process. A request over the bound is answered before any platform read: HTTP `429`, `Retry-After: 1`, a JSON-RPC error body with the request's `id` and code `-32000`, message `Too many concurrent requests`, `data.code` `MCP_BUSY_CALLER`. `429` is the caller's answer, so kn-core's breaker does not count it (p4/04 C29). A notification (`202`) and a refusal that needs no platform read (p5/14 C8, p8/12 version checks) take no slot. **Amended by kn-dev spec [p8/37](37-mcp-fast-path.md) R19d:** each further read a `view_open` runs at once takes a slot of the caller's too. | new; p5/14 C8 (amended) |
| R7 | **Per-process bound in kn-mcp.** kn-mcp runs at most `mcp.max-in-flight` requests at once across all callers, per process. A request over the bound waits up to `mcp.max-in-flight-wait-ms` for a slot. If none frees, it is answered like R6 but with HTTP `503` and `data.code` `MCP_BUSY`. A request waiting for a slot holds no catalog. **Amended by kn-dev spec [p8/37](37-mcp-fast-path.md) R19d:** each further read a `view_open` runs at once takes a slot of the process's too. | new |
| R8 | **The slot follows the stream.** A slot (R6, R7) is taken when the call is parsed and released when its event stream ends: answered, failed, timed out at the route deadline, or dropped by the client. A client that disconnects frees its slot at once, and the work stops at its next await. | p5/14 C18 (route deadline) |
| R9 | **The bound reaches the View.** `show_view`'s structured result (`view-result.v1`) gains `limits.maxRelaysInFlight`: the install's `max-view-relays-in-flight`, never above `max-in-flight-per-caller`. A result without it (an older kn-mcp) means 4. | p8/08 R2 (result shape) |
| R10 | **One copy of a page.** `read_definitions` moves each page's array into the list instead of cloning it. A catalog read releases the raw definitions once the `Catalog` is built, before the tool runs. The peak heap of one relay's catalog read over the 75-collection fixture is at most 1.25 × the decoded size of its pages. | `catalog.rs` `read_definitions` |
| R11 | **Generic mechanism.** `kn-module`'s router gains an in-flight limiter: a per-process bound and a per-caller bound, each a value the module supplies from a watch it updates in its `ConfigChanged` handler (rule 3), plus the wait. It answers with module-supplied refusal bodies. A module that configures none behaves as today. kn-mcp is its first user. | rule 0: a missing capability of the seam, not a kn-mcp special case |
| R12 | **Telemetry.** `kn_mcp_requests_total{method, outcome}` gains outcomes `busy-caller` and `busy`. A gauge `kn.mcp.in_flight` reports slots held per process. kn-mcp logs one `WARN` `mcp request shed` per refusal, with the reason and the caller's tenant id (never the user id or the body), at most once per caller per second. | p5/14 C19 (closed labels) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | p8/08 R11's "handles `ui/notifications/host-context-changed` … by re-opening the session" becomes R1: re-open only for a member the View reads. | yes (fewer reads) | A height change is the View's own doing; re-opening for it is a loop |
| C2 | p8/08 R16a's "a view with 12 sources costs about 36 platform requests on open, and this slice accepts that" stays true per open. R1–R4 bound how many opens and relays there are, and R6–R7 bound what kn-mcp holds. No catalog cache is added. **Amended by kn-dev spec [p8/37](37-mcp-fast-path.md) R7–R15:** kn-mcp has a catalog cache, with the broadcast and the key this row asks for. | no | Statelessness (p5/14 C8, K2) is kept. A cache would need a rule-3 broadcast and keying by delegated token |
| C3 | kn-mcp gains its first platform settings: `mcp.max-in-flight` (integer 1–1024, default 32) and `mcp.max-in-flight-wait-ms` (0–10000, default 2000), in `kn-protocol/modules/kn-mcp/package/platform/setting-definitions.json`, as kn-notify and kn-files define theirs. kn-mcp is `tenant`-tier, and p4/01 C8 refused any `platform/` file in a tenant-tier package; it is narrowed for this one file in a seeded version only (§10 → The seeded settings file). p5/14 C20's "kn-mcp defines no platform setting" is amended. kn-mcp reads them through its existing settings client and changes them only in `McpSettings::apply` (rule 3). | no | The process bound is about one process's memory, so it must not vary per install. An operator changes it without a deploy (rule 1) |
| C4 | Two install settings in `module-settings.json`: `max-in-flight-per-caller` (integer 1–64, default 8) and `max-view-relays-in-flight` (integer 1–16, default 4). | no | Per-tenant tuning; the View's bound is capped by the caller's (R9) so a View cannot shed itself |
| C5 | `MCP_BUSY_CALLER` and `MCP_BUSY` are `data.code` values in a JSON-RPC error, not JSON:API errors. They are listed in kn-mcp's OpenAPI (`openapi/modules/kn-mcp.yaml`) beside its other refusals. | yes | The MCP endpoint answers JSON-RPC (CLAUDE.md rule 2: another standard's shape) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A catalog cache or single-flight across requests | Needs a broadcast and a key that is safe across delegated tokens; R6–R10 are enough for the observed load | §0 |
| Lowering kn-core's `modules.routes.*` defaults | They protect kn-core and are shared by every module; a module's capacity is the module's to bound (R11) | p4/06 C17 |
| Raising staging's kn-mcp memory limit | Moves the threshold without removing the cause; an operator may still do it in homelab-argo | — |

## 5. Open questions

None for Craig: R6–R7's defaults are design calls (8 per caller, 32 per process, a 2 s wait).
Measured on staging, one catalog read of 75 collections takes about 0.5 s, so 32 slots carry
about 60 relays a second per pod. The implementer records the measured per-request peak (R10) in
§10 and may change the defaults in the same PR if the measurement disagrees.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `app.test.tsx › a size change or a same-class width change opens nothing`; `› theme, locale, zone and size class each open once` | `@kn/mcp-view` unit |
| R1 | `mcp-view-ui.spec.ts › a host that answers every size change with host-context-changed opens the View once` (the test host of p8/08 R23 echoes each `size-changed` as `host-context-changed` with `containerDimensions`; a 12-source view sends exactly 12 relays in 10 s) | acceptance `platform-modules` (black-box) |
| R2 | `app.test.tsx › a change during a load starts one more open, never two runtimes`; `› a disposed runtime's pending relays are aborted` | `@kn/mcp-view` unit |
| R3 | `host.test.ts › at most maxRelaysInFlight relays pending across sessions`; `› a disposed session's waiting effects are dropped` | `@kn/mcp-view` unit |
| R4 | `host.test.ts › an identical pending GET joins` | `@kn/mcp-view` unit |
| R5 | `host.test.ts › 429 and 503 hold new relays for Retry-After, doubling to 30 s, reset by an answer` | `@kn/mcp-view` unit |
| R6 | `transport::tests::over_the_caller_bound_is_429_before_any_read`; `mcp.spec.ts › one caller past max-in-flight-per-caller is 429 with Retry-After` | kn-mcp unit; acceptance `platform-modules` |
| R7 | `transport::tests::over_the_process_bound_waits_then_503`; `› a waiting request holds no catalog` | kn-mcp unit |
| R8 | `transport::tests::a_dropped_stream_frees_its_slot`; `› a timed-out call frees its slot` | kn-mcp unit |
| R9 | `view::tests::show_view_carries_max_relays_capped_by_the_caller_bound`; `host.test.ts › no limits means 4` | kn-mcp unit; `@kn/mcp-view` unit |
| R10 | `catalog::tests::catalog_read_peak_is_bounded` (a counting allocator over the 75-collection fixture) | kn-mcp unit |
| R11 | `router::tests::limiter_bounds_per_process_and_per_caller`; `› no limiter configured is unchanged`; `› limits change only through the watch` | `kn-module` unit |
| R12 | `metrics::tests::busy_outcomes_are_closed_labels`; `transport::tests::shed_log_is_rate_limited_per_caller` | kn-mcp unit |
| C3 | `settings::tests::max_in_flight_changes_only_in_apply` | kn-mcp unit |

## 7. Contracts touched

- `kn-protocol/modules/kn-mcp/package/module-settings.json`: `max-in-flight-per-caller`,
  `max-view-relays-in-flight` (C4).
- `kn-protocol/modules/kn-mcp/package/platform/setting-definitions.json` (new): `mcp.max-in-flight`,
  `mcp.max-in-flight-wait-ms` (C3).
- `kn-protocol/schemas/mcp/view-result.v1.schema.json`: `limits.maxRelaysInFlight` (R9), optional.
- `kn-protocol/openapi/modules/kn-mcp.yaml`: the `429` and `503` answers of the `mcp` route (R6,
  R7, C5).
- kn-mcp's module version is bumped (a new setting and a result member).

## 8. Docs to update

`kn-mcp/CLAUDE.md` (the bounds and their settings), `kn-sdk-rust/crates/kn-module` docs (the
limiter), p8/08 R11, R12 and R16a and p5/14 C8 and C20 (each pointing here), `specs/p8/README.md`
(this row), `inventory/features.yaml` (`mcp.view-app`, `mcp.transport` notes), and this status
line.

## 10. Implementation notes

**The seeded settings file.** C3 assumed kn-mcp could ship `platform/setting-definitions.json`
as kn-notify and kn-files do, but those are `platform`-tier and kn-mcp is `tenant`-tier, and
core-modules' package check refused every `platform/` file in a tenant-tier package (p4/01 C8:
"a tenant's fetch never writes a platform row"). Design call: `core_modules::package::check`
admits exactly `platform/setting-definitions.json` in a tenant-tier package when the version's
source is `Source::Seed`, the distribution's own seed, which only `migrate` applies (through
`kn_core::module_seed::register_with`, owner `module:kn-mcp`). Every other `platform/` file, and
that file in a fetched or registered version, stays `PLATFORM_CONTENT_NOT_ALLOWED`. A tenant's
install plan already leaves `platform/` files out. p4/01 C8 is amended to say so. Test:
`core_modules::package::tests::seeded_tenant_tier_may_define_platform_settings`.

**R10, measured.** `read_definitions` already moved each page's array into the list (the
`page.clone()` the extractor saw is gone on `main`), and `read_definitions_and_permissions` drops
the raw definitions as it returns the built `Catalog`, before any tool runs. The test feeds
`read_definitions` one decoded page of 75 collections with 12 fields each (1,076,551 bytes
decoded, under the test build's allocator) and counts every byte the read allocates or grows
by `realloc` beyond it: 6,233 bytes, so the peak is at most 1.006 × the decoded size (the bound is
1.25 ×). The count is an upper bound of the peak: it treats nothing as freed. The defaults of R6–R7
stand.

**The limiter.** `kn_module::InFlight` (router.rs) holds `InFlightLimits { per_process,
per_caller, wait }` from a `watch` the module writes in its `ConfigChanged` handler (kn-mcp:
`McpSettings::apply` from `mcp.max-in-flight` and `mcp.max-in-flight-wait-ms`). A route handler
calls `RouteInput::admit(per_caller, refuse)`: the caller is `(tenant id, sub)` of the
assertion; over the per-caller bound it answers `429` at once, else it waits up to `wait` for a
process slot and answers `503`; both carry `Retry-After: 1` and the module's body. The `Slot` it
returns is held by `Slot::hold(stream)`, so it frees when the stream ends or is dropped. A
module that sets no limiter gets `Slot::unbounded()`. kn-mcp takes the slot after `parse`, so a
notification and a parse refusal take none (R6).

**The View.** `RelayGate` (`host.ts`) is the one gate of a View, made once per bridge in
`app.tsx` and passed to every session's `createViewHost` and to `relayFetch`, so the record
blocks' own reads count too. A runtime's `dispose()` aborts its driver's effect controllers: a
pending relay's `tools/call` is cancelled through the bridge and a waiting one is dropped (R2,
R3). A busy refusal is the tool result's `status` `429`/`503`, or the host's JSON-RPC error whose
`data.code` is `MCP_BUSY_CALLER` or `MCP_BUSY` (`BridgeError` now keeps `data`). The hold is the
`Retry-After` when given, else 1 s doubling per consecutive refusal, at most 30 s; an answered
relay resets it. `materialKey` (`app.tsx`) is the theme, locale, zone and size class; a width
the host does not name is the View's own.

**Black-box.** `mcp-view-ui.spec.ts › P8.21 … opens the View once` (the test host's
`echoSizeChanges`) and `mcp.spec.ts › load bounds › one caller past max-in-flight-per-caller is
429 with Retry-After` are written and type-checked, tagged `@p8-21`, and have not run against a
stack; they join `acceptance/gate/p8.yaml` once they pass there.
