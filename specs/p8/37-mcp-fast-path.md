# P8.37 — MCP fast path: narrow reads, a catalog cache, one-call views and compact schemas (security)

> **Status:** 🟢 Built and merged (2026-12-27; §9 has the measurements, the staging repeat of §0 and what
> changed in this spec while building). Spec reviewed by Craig,
> 2026-12-27; §5 decided; a separate security review's eight findings are written in, §10. **Security slice**: it touches kn-mcp's crates, `modules/kn-mcp/`,
> `schemas/mcp/`, `ui/mcp-view/`, `@kn/mcp-view`, `kn-module` and `core-authz`, so the code PR waits
> for Craig's review (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-mcp/` (`transport.rs`, `catalog.rs`,
> `automation.rs`, `operations.rs`, `view.rs`, `tools.rs`, `settings.rs`, `wiring.rs`,
> `metrics.rs`, `tree.rs`, new `cache.rs` and `open.rs`), `kn-core/` (`core-authz` `collections.rs`,
> `core-metadata` `collection_schema.rs`, `core-views` `value.rs`), `kn-sdk-rust/` (`kn-module`
> `client.rs`, `kn-nats` `config.rs` and `broadcast.rs`), `kn-ui-core/` (`values.rs`),
> `kn-protocol/` (§7), `kn-sdk-web/` (`packages/mcp-view`), `acceptance/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session
> **Reference:** none in today's Kelta. Amends p5/14 C8 and C11, p5/16 C10, p8/08 R16a and p8/21 R6,
> R7 and C2.

## 0. Why now

A person's own agent, over MCP, is becoming the main way into Kelta. Six read-only calls were timed
one after another on staging (2026-12-27, one user, a tenant of 134 collections, little data):

| Where the 16.7 s went | Time | Share |
|---|---|---|
| The model, between calls | 10.6 s | 63% |
| Outside kn-mcp (client, network, edge, core's proxy) | 3.0 s | 18% |
| **kn-mcp re-reading the caller's catalog** | **2.7 s** | **16%** |
| The read that answers the question | 0.3 s | 2% |
| The rest of kn-mcp | 0.1 s | 1% |

Inside kn-mcp, about nine tenths of the time is the catalog. Per call:

| Call | In kn-mcp | Catalog | The answer |
|---|---|---|---|
| `aggregate_records`, `list_approvals`, `search` (whole catalog) | 777–881 ms | 717–749 ms | 31–131 ms |
| `describe_collection`, `list_records`, `get_record` (narrow, p5/14 C11) | 206–237 ms | 166–171 ms | 29–56 ms |

Four causes, one per part of this slice:

1. **Most tools read everything.** Only six tools read narrowly. The others send up to six reads, one
   after another. The largest, `collection-definitions`, takes 424–464 ms because core loads every
   field of every collection. Most tools use only the collections' names.
2. **Nothing is remembered.** The next call reads it all again. Four parallel aggregates took
   1.13–1.22 s each, against about 0.8 s alone.
3. **A view needs many round trips.** Each source is its own `view_request`, at most four at a time,
   and each re-reads the definitions and the permissions. A 12-source view is about 36 platform
   requests (p8/08 R16a). By estimate, not measurement, it takes 3–4 s to fill.
4. **`describe_collection` says everything twice.** One 39-field collection answered 35.3 KB of
   JSON: `fields` 21.6 KB (10.1 KB of it operator lists) and `schema` 10.8 KB. The model's step
   after it took 4.5 s, against about 1.5 s after the other calls (one sample).

**What this slice can and cannot do.** It removes most of the 2.7 s, shortens the wait for a view, and
gives the model less to read. It does not remove the model's own time between calls or the 3.0 s
outside kn-mcp (§4).

## 1. Scope

Inventory rows: `mcp.transport`, `mcp.user-record-tools`, `mcp.operation-tools`,
`mcp.user-automation-tools`, `mcp.user-search-tools`, `mcp.view-app` (each amended).

Each MCP call reads only the parts of the catalog it needs, and reads them together. kn-mcp keeps those
parts per delegated token until a broadcast says they changed. A view's first reads travel in one host
call. `describe_collection` answers a compact schema unless asked for all of it. No gate suite moves.

**Targets.** Measured at kn-mcp on the fixture of core's `request_cpu.rs` (160 collections of 40
fields), in a release build:

| What | Today (staging) | Target, warm | Target, cold |
|---|---|---|---|
| Catalog part of any `tools/call` | 166–749 ms | p95 ≤ 5 ms | p95 ≤ 200 ms |
| `tools/list` (always cold, R8) | p50 about 1.0 s | — | p95 ≤ 400 ms |
| `view_open`, 12 sources, in kn-mcp | not measured | p95 ≤ 500 ms | p95 ≤ 800 ms |
| `describe_collection`, a 40-field collection | 35 KB | ≤ 12 KB | ≤ 12 KB |

The implementer records the results, and one staging repeat of §0's six calls, in §9. These are
evidence for the review, not CI assertions: only R20's sizes and the read counts of R1–R13 are tested.

## 2. Behavior to keep

### Narrow reads

| # | Rule | Reference |
|---|---|---|
| R1 | **Parts.** kn-mcp's catalog is made of parts, each read on its own: **index** (`name`, `displayName`, `systemCollection` of the collections core lists, which are not only the readable ones: R5a), **permissions** (`GET /api/me/permissions`), **definition(c)** (one collection's `schema`), **summary** (the index with `description` and `schemaHash`), **me** (`GET /api/me`), **flows** (`launchable-flows`), **actions** (`module-actions`) and **config types**. | `catalog.rs` `read_definitions_and_permissions`, `automation.rs` `read` |
| R2 | **A call reads its tool's parts and no other.** Every tool reads the index and the permissions, plus:<br>• `create_record`, `update_record`, `seed_records`: definition(c), for the types of its references;<br>• `list_collections` and `kn://collections`: summary;<br>• `list_approvals`: me;<br>• `run_flow`, `describe_flow`, `list_flow_runs`: flows; the other flow-run tools: nothing more;<br>• a module-action tool: actions;<br>• config tools, `seed_records` included: config types;<br>• `show_view`, `show_record`, `view_open`: the definitions of the collections the view names (R3);<br>• `list_records`, `get_record`, `delete_record`, `describe_collection`, `view_request`, `search`, `submit_for_approval`, `describe_view_components` and every operation tool: nothing more.<br>The table is one closed `match` over the tool. A tool with no arm does not compile or fails a unit test. | `transport.rs` `NARROW_TOOLS`, `catalogs`; `tools.rs` `linkage`; `config_tools.rs` `references_of` |
| R3 | **A view's definitions.** The collections are those of `core_views::record::record_collections`, read with one `filter[name][in]`. When the check of the definition (p8/08 R3, p8/10 R11) then finds a problem, the reference targets of those collections are read once and the check runs again. If problems remain, every definition is read and the check runs a last time, so a refusal carries the same codes and pointers as today. | `view.rs` `ViewCatalog::of` |
| R4 | **Parts are read together.** The parts a call needs that are not in the cache are sent concurrently. One exception: config types are read only once the permissions show `VIEW_SETUP`, as today. The call fails, or drops the tools of the failed part, by today's rule for that part: a failed actions read leaves only the action tools out, and p9/06 R54 holds below the root. | `catalog.rs` `Catalog::read` |
| R5 | **The same answer.** For one caller and one state of the tenant, every tool's listing, admission, refusal (code, pointer, the names in an enum error) and result are the same as with the whole catalog, except where §3 says otherwise. `max-operation-tools` cuts the same tools, since the gates need only the index and the permissions. | p5/14 C11, p8/05 C4, C7 |
| R5a | **Names are filtered by permission.** Core's definitions list names every active collection, readable or not. kn-mcp uses the index only together with the caller's permissions, filtered exactly as today's enums are. No tool listing, enum, error text, resource list or log names a collection the caller cannot read. `list_collections` and `kn://collections` leave out a collection on which the caller has no action, too. Core's own `/api/me/permissions` (`get_my_permissions`, a view result's `permissions`) is passed on as core answers it. | `core-authz` `collections.rs` `definitions_once`; `catalog.rs` `enum_of` |
| R6 | **Core's index read.** `GET /api/collection-definitions` whose `fields[collection-definitions]` is a subset of `name`, `displayName`, `systemCollection`, and which has no `include`, answers from the active `collections` rows alone. It reads no field, user definition, reference or related list and builds no schema. Its document (resources, order, paging, `meta`, links) equals the same request answered the long way, for a root caller, a caller below the root and a delegated caller. The authorization decision before the read does not change, and the list keeps leaving out the collections a caller below the root may not see. | `core-authz` `collections.rs` `definitions_once`; `core-metadata` `collection_schema.rs` `active_collections` |

### The catalog cache

| # | Rule | Reference |
|---|---|---|
| R7 | **What is kept.** Each kn-mcp process keeps the parts of R1, built into kn-mcp's own types, in memory. It keeps no record, search result, approval, saved view, view definition, token, or failed or partial read. | p5/14 C8 (amended by C1) |
| R8 | **`tools/list` always reads.** It never answers from the cache. It reads its parts afresh and stores them, so a list is as current as today and the calls after it are warm. | p5/14 C11; `mcp.spec.ts › a collection created a moment ago is in the next catalog` |
| R9 | **The key is the authority.** An entry's key is the SHA-256 of the call's delegated token, the tenant id and the install settings that shape a part (`max-collections`, `max-flows`, `max-action-tools`). The user id is stored beside it for R11 (a node's drop takes the whole tenant, so no node is kept). Two callers, installs, org assignments or credentials with different tokens never share an entry, and a renewed token starts a new one. kn-module gives kn-mcp the digest only, never the token. | p5/01 C10; p8/21 C2 |
| R10 | **Only a fresh read refuses.** When a refusal rests on a cached part (an unknown or unlisted tool, a name outside an enum, an unknown reference field, arguments that do not match a flow's or an action's schema), kn-mcp reads the call's parts afresh, stores them and decides again. So an agent that has just made a collection or been granted a permission can use it at once, on any replica. | rule 3: read-after-write only beside the broadcast |
| R11 | **Broadcasts drop entries.** kn-mcp follows `KN_CONFIG` and `KN_INVAL` and drops:<br>• on `authz-generations`: every entry of the tenant (profiles, grants, permissions, collections, fields, picklists and module routes all advance this revision in the writing transaction);<br>• on `tenant-modules`: every entry of the tenant; on `module-versions`: every actions part;<br>• on `flows`: the tenant's flows parts;<br>• on `kn.inval.principal.<userId>`: that user's entries; on `kn.inval.org-node.<nodeId>`: every entry of the tenant;<br>• on `kn.config.reload`, a platform event of any followed name, or an event that kn-nats discards (R11a): everything.<br>The cache has its own `KN_CONFIG` subscription, apart from the settings', whose timed reload also runs while NATS is away.<br>Entries change nowhere else, except where R8 and R10 store a fresh read. | `core-events` `authz.rs`; `core-org-tree` `node_events.rs`; `core-identity-data` `users.rs` |
| R11a | **A discarded event is not silent.** Today kn-nats logs and discards an event whose payload it cannot read or whose tenant check fails, before any handler runs. Both followers gain `with_discarded`, a callback that runs for each such event before the next one is handled. kn-mcp's callback drops everything. The hook carries no payload, and it changes nothing for a follower that does not set it. | `kn-nats` `config.rs` `from_broadcast`, `broadcast.rs` `Verdict::Discard` |
| R12 | **No broadcast, no cache.** Until both subscriptions are synchronized, and from an observed disconnect or gap until they are again, kn-mcp drops everything, reads as if the cache were off and stores nothing. It keeps serving: a lost NATS makes kn-mcp slower, not unavailable. | `kn-nats` `config.rs` `with_invalidation`, `with_resynchronized` |
| R13 | **A race never stores an old part.** One clock orders reads and drops. A drop marks its tenant, its user or the process with the clock's next tick; the process mark takes every drop that is not limited to one tenant or user, and every loss of synchronization. A read takes a tick before it is sent. It stores its part only if none of its three marks is later than that tick and both subscriptions are synchronized at that moment; the check and the store are one step under the cache's lock. A mark never goes back or disappears while a read older than it is running, even when its entries are gone. | new |
| R13a | **Joined reads.** Concurrent reads of the same part under the same key join one read, but a call never joins a read sent before a mark it depends on moved. The others share only what the platform answered, a part or an error. When the call that sent the read is cancelled or reaches its deadline, one of the others sends the read again under its own deadline, so no call fails because of another's. | new |
| R14 | **Bounds.** An entry is used for at most `mcp.catalog-cache-max-age-seconds` after its oldest part was read. All entries together hold at most `mcp.catalog-cache-max-bytes`, the least recently used leaving first. A part larger than a quarter of that is not stored. 0 for either turns the cache off. | p8/21 §0: kn-mcp was OOM-killed twice |
| R15 | **A stale entry never widens access.** Every platform read and write still goes to core with the caller's token, and core decides it on current state. Until the drop arrives, the most a stale entry can do is send a request that core refuses, list a name the caller could read a moment ago, or draw a view with old permission flags. | p5/01 C11; `core-authz` `caller.rs` `at_least` |

### One-call views

| # | Rule | Reference |
|---|---|---|
| R16 | **`view_open`.** A new tool, listed where `view_request` is and with the same app-only `visibility`, does the first reads of a view in one call. Its input is the view result's `definition`, `params`, `routes` and `origin`, and the View's `context`: `now`, `timeZone`, `locale`, `sizeClass`, `weekStart`. kn-mcp checks the definition as `show_view`, `show_record` or a draft would for that `origin`. A problem is `INVALID_ARGUMENT` and reads nothing. Permissions come from kn-mcp's own catalog, never from the input. Below the root it is admitted as `view_request` is (`tree.rs`). |
| R16a | **The input is the caller's, not the View's.** App-only `visibility` is for the host to keep: any MCP client can call `view_open` with anything. So `origin` chooses only which checks run, and trusts nothing. Before any check or parse into the core, every definition is measured: at most `max-view-bytes` for a model's or a draft's, and 262144 bytes for `saved`. `params`, `routes` and `context` together are at most 262144 bytes, and `context` must name a known time zone and a well-formed locale. A View whose own input is over a bound falls back to relays (R19b). | `view.rs` `check_saved`, `max_view_bytes` | p8/08 R1, R13; p8/10 R11 |
| R17 | **The core runs in kn-mcp.** kn-mcp opens a read-only `kn-ui-core` session with the View's catalog, settings defaults and context. It sends the session's `http` effects, feeds the answers back, sends the effects that follow, and so on until the core asks for nothing more or a bound is met. The session is then dropped, and with it everything it held (R17b). Only `GET` effects are sent. Every other effect is ignored. | p2/46; p8/10 R14 |
| R17a | **The core never runs on the async workers.** The definition's check and every step of the core (open, and each answer fed) run on blocking threads, at most `mcp.max-view-cores` at once in the process. A step waits for a free place no longer than the call's time bound. The bound is checked before each step, and a session past it is not stepped again. A step cannot be interrupted, so the places are the limit on what a hostile definition can take: core, identity and the other modules of an all-in-one `kn` keep their workers. A step that panics ends that call as a failed `view_open` (R19b; the tool error `VIEW_OPEN_FAILED`), frees its place and leaves the process running. A call whose check or first step finds no place in time answers with no answers and `complete` false. | `kn-ui-core` `core.rs` `settle_jobs`; `kn/Cargo.toml` |
| R17b | **Nothing of a session stays.** Compiled patterns belong to the session and are dropped with it. Today `kn-ui-core` keeps up to 256 of them per thread, by pattern text, at the regex crate's default of 10 MiB each, and a view's author writes those patterns. One pattern compiles to at most 1 MiB, and one session holds at most 8 MiB of them. A pattern over either bound matches nothing, as one that does not compile does today. Both bounds are one type, `core-views` `pattern::Patterns`, which the view check uses too, one per check: the check runs in kn-mcp as well, and a view of nothing but patterns kept it busy for seconds. A pattern counts as the smallest of 16 KiB, 64 KiB, 256 KiB and 1 MiB it compiles within, and one that fits none counts as the largest size tried, since trying took that work. A form field's own check (`fields.rs`) has the 1 MiB bound too, and leaves a pattern over it to the server. | `values.rs` `PATTERNS`; `core-views` `value.rs`, `pattern.rs` |
| R18 | **The same admission.** Each read passes p8/08 R14's checks, in their order, with the caller's catalog, and is sent as R15 there. A refused read is recorded as the `403` the relay would have given; one that rests on a kept part (a collection the kept catalog does not have, or a tool it does not list) is left out instead, so the relay decides it on a fresh read (R10). A read no catalog would admit, such as a system collection's, is the `403` whatever was kept: a record page always asks for some. `view_open` can read nothing that `view_request` cannot. | `view.rs` `admit`, `relay_inner` |
| R19 | **The answer.** The result is `{contractVersion, answers, complete}`. Each answer is `{path, query, status, headers, body}`, with the path and ordered query exactly as the core asked. `complete` is false when a bound stopped it:<br>• `max-view-open-reads` reads;<br>• `view-open-wait-ms` since the call began;<br>• the route's deadline less 2 s;<br>• `max-result-bytes`: the answer that would pass it is left out and no more reads are sent.<br>Reads still running at the bound are cancelled and left out. Reads run at most `max-view-relays-in-flight` at a time, within R19d. A `401`, `429` or `503` answer is left out, so the View's own relay meets it. | p8/21 R3, R6, R8 |
| R19a | **The View uses it once.** On its first open the View sends `view_open` while it compiles its core. That session's reads wait for the result. A read equal to an answer (path and ordered query) takes that answer, once. Every other read, and every read after the first open settles (a refresh, a re-open, a page or filter change), goes through `view_request`. The View opens its core with the same `now` it sent. | `host.ts` `RelayGate`; p8/21 R1–R5 |
| R19b | **It can only help.** If `view_open` is unknown (an older kn-mcp), refused, failed, or not answered within `view-open-wait-ms` plus 1 s, the waiting reads go through `view_request` as today. The person sees no error from it. The view result's `limits` gains the optional `viewOpenWaitMs`, the install's wait, so the View knows how long to hold: 0 when `view_open` is off (the View sends none), 1500 when absent. | p8/08 R11 |
| R19c | **Record data stays out of the conversation.** `show_view` and `show_record` results change only by R19b's `viewOpenWaitMs`: they hold no record data. `view_open`'s text content is one fixed sentence, and its data is only in `structuredContent`, as `view_request`'s is. | p8/08 R4, R16 |
| R19d | **Each read counts.** The call holds one p8/21 slot, and its first read runs in it. Every further read that runs at the same time first takes a slot of the caller's and of the process's, without waiting, and gives it back when it ends. If either has none free, the read waits for one of the call's own reads to end. So a caller never has more than `max-in-flight-per-caller` platform reads of views at once, whether they come by `view_open` or by `view_request`. kn-module stops reading an answer at the bytes `max-result-bytes` still leaves, not at its own 8 MiB. | p8/21 R6–R8; `kn-module` `client.rs` `MAX_ANSWER_BYTES` |

### Compact schemas

| # | Rule | Reference |
|---|---|---|
| R20 | **Compact by default.** `describe_collection {collection}` answers one JSON object: `name`, `displayName`, `displayField`, `schemaHash`, `schema`, `operators`, `relatedLists`. `schema` is the served JSON Schema without `x-kn-operators`. `operators` maps each field type present to its operator names, and a field whose operators differ from its type's has its own entry under its name. For the fixture's 40-field collection the result is at most 12 KB and at most 40% of the full one. | `kn-core` `collection_schema.rs`; §0 |
| R21 | **Nothing an agent needs is lost.** A property keeps every member `kn://docs/collections` explains. When a field has one of these and the served schema does not say it, the property gains it: `derive`, `applicableWhen`, and, when true, `deprecated`, `readOnly`, `x-kn-unique` and `x-kn-immutable`. A label is in `title`. Hidden fields stay hidden: the compact form is built from the caller's own answer and adds nothing to it. | `kn-mcp/docs/agents/collections.md` |
| R22 | **All of it on request.** `describe_collection {collection, detail: "full"}` answers today's document unchanged, and so does the resource `kn://collections/{name}`. | p5/14 C12, C15 |
| R23 | **Long name lists are not repeated in every tool.** When a tool's `collection` enum would hold more than `max-listed-collection-names` names, `tools/list` gives that argument as a string whose description says that `list_collections` names them. The call is checked against the same names as before, and a wrong name is the same `INVALID_ARGUMENT` that lists them. | p5/14 C12; p8/05 C4 |

### Telemetry

| # | Rule | Reference |
|---|---|---|
| R24 | **Where the time goes.** kn-mcp records, with closed labels and no tenant, user, collection or token:<br>• `kn_mcp_call_phase_duration_seconds{phase}`, phase `catalog`, `platform` or `render`;<br>• `kn_mcp_catalog_cache_total{part, outcome}`, outcome `hit`, `miss`, `joined`, `bypass` or `recheck`;<br>• the gauge `kn_mcp_catalog_cache_bytes`;<br>• `kn_mcp_view_opens_total{outcome}`, outcome `complete`, `partial`, `refused` or `failed`.<br>The log line `mcp catalog read` stays and gains `parts` and `cached`. | p5/14 C19 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | p5/14 C8 and C11 ("nothing is kept after the request", "with no cache"), p8/08 R16a and p8/21 C2 are amended by R7–R15. p8/21 R6 and R7 are amended by R19d: a slot is also taken by a read of a `view_open`. kn-mcp still needs no session and no sticky routing: any replica answers any call. | no | p8/21 named the two conditions for a cache, a rule-3 broadcast and a key that is safe across delegated tokens. R9 and R11 meet them |
| C2 | p5/16 C10's "the catalog is rebuilt first, so a lost tool is unknown" becomes: a lost tool is unknown once the drop arrives. Until then core refuses the call (`403`, or the resource's own `404`). | yes, briefly | R15. Core was always the decision |
| C3 | `describe_collection` answers another shape by default (R20). | yes | It was over half duplicate. Nothing is in production, so no version switch is needed. The tool's description, `kn://docs/collections` and `kn://docs/records` change with it |
| C4 | New platform settings beside `mcp.max-in-flight`: `mcp.catalog-cache-max-bytes` (0–268435456, default 67108864), `mcp.catalog-cache-max-age-seconds` (0–3600, default 60) and `mcp.max-view-cores` (1–16, default 2; R17a). They change only in `McpSettings::apply`. | no | One process's memory and CPU. 0 is the switch that turns the cache off without a deploy |
| C5 | New install settings: `max-view-open-reads` (0–100, default 40; 0 stops listing `view_open`), `view-open-wait-ms` (100–10000, default 1500) and `max-listed-collection-names` (1–2000, default 60). | no | Rule 1 |
| C6 | `kn-ui-core` becomes a dependency of `kn-mcp`, as a native crate. `kn-ui-core` stays pure and does no I/O. kn-mcp is its host here. | no | The core alone knows which reads follow from which answers. Copying that into kn-mcp would be a second runtime. It is also the piece a later output format (§4) would need |
| C7 | The `@kn/mcp-view` build also writes `ui/mcp-view/core-catalog.json`: the compiled catalog entries and the client settings' defaults its core loads. kn-mcp embeds that file. It also writes `core-requests.json`: the reads the WASM core asks for over the render corpus, which `native_and_wasm_cores_ask_for_the_same_reads` compares with. | no | Both cores must load the same catalog, or the reads would not match. The build's diff check keeps them the same |
| C8 | `kn-ui-core` keeps compiled patterns in the session, with R17b's bounds, on every platform it runs on. | only for a pattern over the bound | One implementation, so the View, the Apple app and kn-mcp still agree. The implementer checks that every pattern of the seeded views and the view corpus is within the bound |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Returning a drawn tree from `view_open` | The View's core draws the same tree from the same answers in a few milliseconds. A tree from the server would need the browser's number and plural formatting there. It becomes worth doing for a host that cannot run the View (Q1) | p2/46 `with_locale`; `@kn/ui-core` `intlLocale` |
| An A2UI output | No host we know of draws it natively yet. C6 puts the core where an adapter would sit | — |
| Record data in `show_view`'s own result | A host may give `structuredContent` to the model, and p8/08 R4 keeps record data out of it | p8/08 R4 |
| Caching record reads | Freshness and permission are per row, and they are 2% of the time | §0 |
| A shared cache (Redis, NATS KV) | It would hold callers' schemas outside the process to save one cold read per replica | §0 |
| The time outside kn-mcp (about 0.45 s a call) | The measurement could not split it between client, network, edge and core's route proxy. It needs its own trace first | §0 |
| `GET /api/me/permissions`' own cost (83–110 ms, 17–22 ms of it in the database) | R7 and R8 leave one such read per token, minute or change. If it still dominates the cold path, it is a core slice | §0 |
| Reads that record blocks make outside the core (`@kn/sdk` in `ViewBlocks`: history, activity) | They stay relays. Most are behind a tab | p8/10 R17 |

## 5. Open questions

None open. Craig decided all three on 2026-12-27, each as recommended:

- **Q1. Answers or a drawn tree from `view_open`? Answers** (R19). It is the smaller change, and a
  wrong guess costs one extra relay, never a wrong picture. A drawn tree helps only hosts that cannot
  run our View, and none is confirmed.
- **Q2. May a lost permission stay listed for a moment? Yes** (C2, R15). Core refuses the call at once
  either way. The alternative, asking core on every call whether anything changed, is exact but adds a
  round trip to every call.
- **Q3. Compact `describe_collection` by default? Yes** (R20), with `detail: "full"` for the rest. If
  the full form stayed the default, agents would rarely ask for the small one.

Design calls, not questions: the defaults of C4 and C5.

## 6. Test map

`mcp-fast-path.spec.ts` and `mcp-fast-path-ui.spec.ts` are new files in
`acceptance/platform-modules/tests/`. kn-mcp unit tests count platform requests with the `Fake` API of
`tools::tests`.

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `kn-mcp catalog::tests::each_tool_reads_its_parts_and_no_other` (every tool name, every generated operation), `::a_tool_without_an_arm_fails` | kn-mcp unit |
| R3 | `kn-mcp view::tests::a_view_reads_only_the_definitions_it_names`, `::a_related_target_is_read_once_more`, `::a_refusal_equals_the_whole_catalogs` (over the view corpus) | kn-mcp unit |
| R4 | `kn-mcp catalog::tests::missing_parts_are_sent_together`, `::config_types_wait_for_view_setup`, `::a_failed_actions_read_drops_only_action_tools`, `::below_root_reads_as_p9_06` | kn-mcp unit |
| R5 | `kn-mcp transport::tests::narrow_and_whole_catalogs_answer_alike` (every tool: listed, refused, called); `mcp-fast-path.spec.ts › a collection the caller cannot use is refused with the same names` | kn-mcp unit; black-box (negative) |
| R5a | `kn-mcp catalog::tests::an_unreadable_collection_is_named_nowhere` (listings, enums, errors, resources, logs); `mcp-fast-path.spec.ts › an unreadable collection is in no list and no error` | kn-mcp unit; black-box (negative) |
| R6 | `kn_core::authz_it::definition_reads::index_read_equals_the_full_read` (root, below root, delegated; paged, filtered, descending), `::index_read_loads_no_field` (statement count), `::a_wider_fieldset_or_include_reads_the_definitions` | kn-core integration |
| R7 | `kn-mcp cache::tests::only_catalog_parts_are_storable`, `::a_failed_or_partial_read_is_not_stored` | kn-mcp unit |
| R8 | `kn-mcp transport::tests::tools_list_never_answers_from_the_cache`, `::a_call_after_tools_list_reads_no_catalog`; the existing `mcp.spec.ts › a collection created a moment ago is in the next catalog`, unchanged | kn-mcp unit; black-box |
| R9 | `kn-mcp cache::tests::another_token_tenant_or_limit_is_another_entry`; `kn-module client::tests::the_authority_digest_is_not_the_token`; `mcp-fast-path.spec.ts › two users in turn each see only their own collections` | kn-mcp unit; kn-module unit; black-box (negative) |
| R10 | `kn-mcp transport::tests::a_cached_refusal_reads_again_before_it_refuses` (each kind of refusal R10 names); `mcp-fast-path.spec.ts › a new collection is usable by the next call without tools/list` | kn-mcp unit; black-box |
| R11 | `kn-mcp cache::tests::each_broadcast_drops_its_entries_only`, `::a_reload_drops_everything`, `wiring::tests::the_cache_mutates_only_in_its_handlers`; `mcp-fast-path.spec.ts › a revoked read leaves the enum after the broadcast` | kn-mcp unit; black-box |
| R11 | `kn_core::authz_it::delegated::every_input_of_the_meet_broadcasts`: profile, grant, collection, field, install grant, org assignment and node status each emit an event R11 names | kn-core integration |
| R11a | `kn-nats config::tests::a_discarded_event_calls_the_hook_before_the_next` (unreadable payload, another tenant's header), `::a_follower_without_the_hook_is_unchanged`; `kn-mcp cache::tests::a_discarded_event_drops_everything` | kn-nats unit; kn-mcp unit |
| R12 | `kn-mcp cache::tests::unsynchronized_reads_and_stores_nothing`, `::a_lost_subscription_drops_everything` | kn-mcp unit |
| R13 | `kn-mcp cache::tests::a_drop_during_a_read_keeps_it_out` (one case per drop of R11, R11a), `::a_lost_and_regained_subscription_during_a_read_keeps_it_out`, `::a_counter_outlives_its_entries` | kn-mcp unit |
| R13a | `kn-mcp cache::tests::concurrent_misses_send_one_read`, `::a_call_after_a_drop_joins_no_older_read`, `::a_cancelled_or_late_leader_fails_no_other_call` | kn-mcp unit |
| R14 | `kn-mcp cache::tests::max_age_and_bytes_hold`, `::zero_turns_it_off`, `::a_large_part_is_not_stored` | kn-mcp unit |
| R15 | `mcp-fast-path.spec.ts › a read revoked a moment ago returns no record` (revoke, then call at once: never a `200` with data) | black-box (negative) |
| R16 | `mcp-fast-path.spec.ts › view_open is app-only`, `› a bad definition is INVALID_ARGUMENT`; `kn-mcp open::tests::permissions_in_the_input_are_refused`, `::the_check_follows_the_origin` | black-box; kn-mcp unit |
| R16 | `kn-mcp tree::tests::view_open_is_admitted_as_view_request` | kn-mcp unit |
| R16a | `kn-mcp open::tests::a_saved_origin_does_not_lift_the_size_bound`, `::every_input_member_is_bounded`; `mcp-fast-path.spec.ts › an oversized definition is refused for every origin` | kn-mcp unit; black-box (negative) |
| R17 | `kn-mcp open::tests::reads_that_follow_an_answer_are_sent`, `::no_write_leaves_the_session`, `::native_and_wasm_cores_ask_for_the_same_reads` (request lists over the render corpus, written by the mcp-view build and compared in Rust) | kn-mcp unit |
| R17a | `kn-mcp open::tests::no_step_runs_on_an_async_worker`, `::a_session_past_its_bound_is_not_stepped`, `::no_more_steps_at_once_than_places`, `::a_panicking_step_fails_one_call` (an injected panic; the next call works), `::other_requests_answer_while_hostile_views_run` (the worst-case definition of the limits in every place: a plain request still answers); the worst step's time goes in §9, with a target of 250 ms | kn-mcp unit |
| R17b | `kn-ui-core values::tests::a_session_leaves_no_pattern`, `::a_pattern_over_the_bound_matches_nothing`, `::a_session_holds_at_most_its_total`; `core-views value::tests::the_pattern_bound_is_the_cores`, `core-views pattern::tests::a_refused_pattern_is_counted` | kn-ui-core and core-views unit |
| R18 | `kn-mcp open::tests::each_read_is_admitted_as_the_relay_admits_it` (every refusal of p8/08 R14); `::only_a_refusal_that_rests_on_a_kept_part_is_left_out`; `mcp-fast-path.spec.ts › a system collection source answers 403 and is not read` | kn-mcp unit; black-box (negative) |
| R19 | `kn-mcp open::tests::each_bound_stops_it_and_says_incomplete`, `::running_reads_are_cancelled_at_the_bound`, `::busy_and_signed_out_answers_are_left_out` | kn-mcp unit |
| R19c | `mcp-fast-path.spec.ts › show_view and show_record hold no record data`, `› view_open's text is the fixed sentence` | black-box |
| R19a | `host.test.ts › a primed answer is used once`, `› an unmatched read is relayed`; `app.test.tsx › a refresh reads through view_request`, `› the core opens with the now it sent`; `mcp-fast-path-ui.spec.ts › a 12-source view draws with one view_open and no view_request` | `@kn/mcp-view` unit; black-box (browser) |
| R19b | `host.test.ts › an unknown, failed or late view_open falls back to relays`; `mcp-fast-path-ui.spec.ts › with max-view-open-reads 0 the view draws through relays` | `@kn/mcp-view` unit; black-box (browser) |
| R19d | `kn-mcp open::tests::further_reads_take_slots_and_give_them_back`, `::with_no_free_slot_reads_run_one_at_a_time`, `::opens_and_relays_share_one_caller_bound`; `kn-module client::tests::an_answer_is_read_only_to_the_given_bound` | kn-mcp unit; kn-module unit |
| R20 | `kn-mcp tools::tests::compact_schema_shape_and_size`, `::a_field_with_its_own_operators_is_named`; `mcp-fast-path.spec.ts › describe_collection is compact by default` | kn-mcp unit; black-box |
| R21 | `kn-mcp tools::tests::every_documented_member_survives` (the members are parsed from `docs/agents/collections.md`), `::derive_condition_and_deprecated_are_carried`; `mcp-fast-path.spec.ts › a hidden field is in neither form` | kn-mcp unit; black-box (negative) |
| R22 | `mcp-fast-path.spec.ts › detail full equals the platform's document`, `› the collection resource is unchanged` | black-box |
| R23 | `kn-mcp catalog::tests::a_long_enum_becomes_a_described_string`, `::the_call_still_checks_the_name` | kn-mcp unit |
| R24 | `kn-mcp metrics::tests::fast_path_labels_are_closed` | kn-mcp unit |
| C1 | `kn-mcp transport::tests::two_processes_answer_alike` (two caches, calls in turn) | kn-mcp unit |
| C2 | R15's and R11's black-box cases | black-box |
| C3 | R20–R22's cases | — |
| C4, C5 | `kn-mcp settings::tests::cache_settings_change_only_in_apply`, `::fast_path_settings_and_defaults` | kn-mcp unit |
| C6 | `scripts/test_ui_core_deps.py`: `kn-ui-core` gains no dependency | CI |
| C7 | the `MCP view app` job's diff check over `core-catalog.json` | CI |
| C8 | R17b's cases; `kn-ui-core values::tests::every_seeded_and_corpus_pattern_is_within_the_bound` | kn-ui-core unit |

Suites that read `collection` enums from `tools/list` configure kn-mcp 1.32.0 and later with
`max-listed-collection-names` 2000, so R23 does not depend on how many collections a shared test tenant
has. The fixture uses the installed module version, including when an earlier cumulative phase gate
runs against a later distribution.

## 7. Contracts touched

- `kn-protocol/schemas/mcp/view-open.v1.schema.json` (new): `view_open`'s input and result.
- `kn-protocol/ui/mcp-view/core-catalog.json` (new, generated): C7.
- `kn-protocol/modules/kn-mcp/package/module-settings.json`: C5.
- `kn-protocol/modules/kn-mcp/package/platform/setting-definitions.json`: C4.
- `kn-protocol/openapi/core/collections.yaml`: a note that the index fieldset (R6) is the cheap read.
  No shape changes.
- `kn-protocol/ui/mcp-view/core-requests.json` (new, generated): R17's comparison.
- `kn-protocol/schemas/mcp/view-result.v1.schema.json`: the optional `limits.viewOpenWaitMs` (R19b).
- kn-mcp's module version is bumped.

## 8. Docs to update

`kn-mcp/CLAUDE.md` (the parts table, the cache and what drops it, `view_open`),
`kn-mcp/docs/agents/collections.md` and `records.md` (the compact form, `detail`), kn-mcp's
instructions, `kn-core/CLAUDE.md` (the index read), `kn-sdk-rust`'s `kn-module` docs (the authority
digest) and `kn-nats` docs (`with_discarded`), `kn-ui-core/CLAUDE.md` (the pattern
bounds), the new paths in `.github/security-paths.yaml` where a listed directory does not already
hold them (`kn-ui-core`'s `values.rs` and `kn-nats`' `broadcast.rs` among them), a pointer here from
p5/14 C8 and C11, p5/16 C10, p8/08 R16a and p8/21 R6, R7 and C2,
`specs/p8/README.md`, `inventory/features.yaml` (the §1 rows' notes), and this status line.

## 9. As built

**How it was measured** (2026-12-27): the branch's release image in the all-in-one gate stack, two `kn`
processes behind the edge, on a laptop that other work was using too. The tenant held 162 user collections,
160 of them with 40 fields and a grant each. One admin sent one call at a time: 30 of each with the cache
turned off (`mcp.catalog-cache-max-bytes` 0) and 40 of each with it on. Times are kn-mcp's own, from
`mcp catalog read` and `mcp request answered`, so they leave out the edge and core's proxy.

| What | Target, warm | Measured, warm | Target, cold | Measured, cold |
|---|---|---|---|---|
| Catalog part of a `tools/call`, p95 | ≤ 5 ms | 0.14–0.27 ms | ≤ 200 ms | 86–92 ms |
| `tools/list`, whole request, p95 | — | — | ≤ 400 ms | 140–147 ms |
| `view_open`, 12 sources, whole request, p95 | ≤ 500 ms | 104 ms | ≤ 800 ms | 214 ms |
| `describe_collection`, 40 fields | ≤ 12 KB | 4.9 KB | ≤ 12 KB | 4.9 KB (16% of the full 31.5 KB) |

The catalog rows are `list_records`, `describe_collection`, `create_record` and `view_open`. One warm
`create_record` of 40 read its definition afresh and took 21 ms; it is outside the p95.

- **The cache's size:** 265,092 bytes, the largest `kn.mcp.catalog_cache.bytes` a process reported for this
  one caller (the gauge is exported at intervals). The default bound of 64 MiB therefore holds about 250
  such callers.
- **The worst core step** (release build, `open::tests`' hostile views, one step each): 32 ms for a view of
  nothing but large patterns, which the check now refuses; 27 ms for patterns within the bound; 12 ms for
  formulas; 6 ms for texts; under 1 ms for nesting and chains. Before the shared pattern bound (R17b) that
  first check took 16–22 s in a debug build.
- **The black-box run:** the gate groups `mcp-views` and `mcp-transport` passed 137 of 137 cases on the same
  images, all-in-one topology.

**The staging repeat of §0** (2026-12-27, right after the deploy of the merge; 134
collections, one user, the calls one after another; one sample each, so read them as sizes, not percentiles).
Times are kn-mcp's own:

| Call, in the order sent | Catalog, §0 | Catalog, now | In kn-mcp, §0 | In kn-mcp, now |
|---|---|---|---|---|
| `aggregate_records`, cold | 717–749 ms | 167 ms | 777–881 ms | 244 ms |
| `list_approvals`, cold | 717–749 ms | 110 ms | 777–881 ms | 219 ms |
| `search` | 717–749 ms | 0.3 ms | 777–881 ms | 153 ms |
| `describe_collection` | 166–171 ms | 0.4 ms | 206–237 ms | 45 ms |
| `list_records` | 166–171 ms | 0.3 ms | 206–237 ms | 30 ms |
| `get_record` | 166–171 ms | 0.3 ms | 206–237 ms | 35 ms |
| All six | 2.7 s | 0.28 s | about 3.1 s | 0.73 s |

Sent again, `aggregate_records` took 61 ms (catalog 0.2 ms) and `list_approvals` 36 ms (0.5 ms).

**One cold read per core replica.** Each core process mints and keeps its own delegated token for a caller, and
the cache's key is the token (R9). Staging runs two core replicas, so the first two calls were both cold, and a
caller's first call through each replica always is.

**What building changed in this spec.** No decision of §5 moved.

- R5a: `list_collections` leaves out a collection on which the caller has no action; core's own permissions
  answer is passed on as it is.
- R9: no org node is stored, since a node's drop takes the whole tenant. R11: the cache has its own
  `KN_CONFIG` subscription.
- R13, R13a: one clock and three marks instead of three counters. The guarantee is the same.
- R17a, R19b: the failure is the tool error `VIEW_OPEN_FAILED`; the view result tells the View how long to
  wait (`limits.viewOpenWaitMs`), so `view-result.v1` gains an optional member.
- R17b: the view check shares the bound with the core (`core-views` `pattern.rs`), because the check runs
  a stranger's patterns in kn-mcp too, and a refused pattern counts.
- R18: only a refusal that a fresh catalog could reverse is left to the relay. Without this, a record page
  opened from a kept catalog stopped at its first system collection.
- R21: the members a compact property may gain are listed in full. C7: the build also writes
  `core-requests.json`, which the test of R17 reads.

**A fixture that was already stale:** `mcp-saved-views-ui.spec.ts` drew a related list its parent did not
name, which p8/23 made opt-in. The fixture now names it; no product code changed for it.

## 10. Security review of this spec

A separate reviewer read the draft against the code on 2026-12-27. It found no path to another caller's
or tenant's data. Eight findings held and are written in:

| Finding | Severity | Rules |
|---|---|---|
| A caller's definition ran the synchronous core on the shared async workers | high | R17a, C4 |
| Compiled patterns outlived the call, per thread | high | R17b, C8 |
| A wide drop or a lost subscription during a read did not stop its store | medium | R13 |
| One slot covered several platform reads at once | medium | R19d, C1 |
| kn-nats discards an unreadable event before kn-mcp can drop anything | low | R11a |
| `origin: saved` skipped the size bound | low | R16a |
| A joined read could fail with another call's cancellation | low | R13a |
| The index was called "readable", but core lists every active collection | low | R5a |

One more was refuted: an admin cannot edit a module action's `flow-tools` row, since only packages write
it. R10 still covers a refusal by a cached action schema.
