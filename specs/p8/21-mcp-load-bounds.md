# P8.21 — kn-mcp load bounds: a View opens once, and kn-mcp sheds load before memory runs out (security)

> **Status:** ⚪ Draft (extractor, 2026-12-10). **Security slice**: the code PR touches kn-mcp's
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
| R6 | **Per-caller bound in kn-mcp.** kn-mcp runs at most `max-in-flight-per-caller` requests at once for one caller (tenant id and user id of the route call's assertion), per process. A request over the bound is answered before any platform read: HTTP `429`, `Retry-After: 1`, a JSON-RPC error body with the request's `id` and code `-32000`, message `Too many concurrent requests`, `data.code` `MCP_BUSY_CALLER`. `429` is the caller's answer, so kn-core's breaker does not count it (p4/04 C29). A notification (`202`) and a refusal that needs no platform read (p5/14 C8, p8/12 version checks) take no slot. | new; p5/14 C8 (amended) |
| R7 | **Per-process bound in kn-mcp.** kn-mcp runs at most `mcp.max-in-flight` requests at once across all callers, per process. A request over the bound waits up to `mcp.max-in-flight-wait-ms` for a slot. If none frees, it is answered like R6 but with HTTP `503` and `data.code` `MCP_BUSY`. A request waiting for a slot holds no catalog. | new |
| R8 | **The slot follows the stream.** A slot (R6, R7) is taken when the call is parsed and released when its event stream ends: answered, failed, timed out at the route deadline, or dropped by the client. A client that disconnects frees its slot at once, and the work stops at its next await. | p5/14 C18 (route deadline) |
| R9 | **The bound reaches the View.** `show_view`'s structured result (`view-result.v1`) gains `limits.maxRelaysInFlight`: the install's `max-view-relays-in-flight`, never above `max-in-flight-per-caller`. A result without it (an older kn-mcp) means 4. | p8/08 R2 (result shape) |
| R10 | **One copy of a page.** `read_definitions` moves each page's array into the list instead of cloning it. A catalog read releases the raw definitions once the `Catalog` is built, before the tool runs. The peak heap of one relay's catalog read over the 75-collection fixture is at most 1.25 × the decoded size of its pages. | `catalog.rs` `read_definitions` |
| R11 | **Generic mechanism.** `kn-module`'s router gains an in-flight limiter: a per-process bound and a per-caller bound, each a value the module supplies from a watch it updates in its `ConfigChanged` handler (rule 3), plus the wait. It answers with module-supplied refusal bodies. A module that configures none behaves as today. kn-mcp is its first user. | rule 0: a missing capability of the seam, not a kn-mcp special case |
| R12 | **Telemetry.** `kn_mcp_requests_total{method, outcome}` gains outcomes `busy-caller` and `busy`. A gauge `kn.mcp.in_flight` reports slots held per process. kn-mcp logs one `WARN` `mcp request shed` per refusal, with the reason and the caller's tenant id (never the user id or the body), at most once per caller per second. | p5/14 C19 (closed labels) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | p8/08 R11's "handles `ui/notifications/host-context-changed` … by re-opening the session" becomes R1: re-open only for a member the View reads. | yes (fewer reads) | A height change is the View's own doing; re-opening for it is a loop |
| C2 | p8/08 R16a's "a view with 12 sources costs about 36 platform requests on open, and this slice accepts that" stays true per open. R1–R4 bound how many opens and relays there are, and R6–R7 bound what kn-mcp holds. No catalog cache is added. | no | Statelessness (p5/14 C8, K2) is kept. A cache would need a rule-3 broadcast and keying by delegated token |
| C3 | kn-mcp gains its first platform settings: `mcp.max-in-flight` (integer 1–1024, default 32) and `mcp.max-in-flight-wait-ms` (0–10000, default 2000), in `kn-protocol/modules/kn-mcp/package/platform/setting-definitions.json`, as kn-notify and kn-files define theirs. p5/14 C20's "kn-mcp defines no platform setting" is amended. kn-mcp reads them through its existing settings client and changes them only in `McpSettings::apply` (rule 3). | no | The process bound is about one process's memory, so it must not vary per install. An operator changes it without a deploy (rule 1) |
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
