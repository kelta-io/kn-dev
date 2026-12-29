# P2.29 — Authorized declarative view runtime

> **Status:** Q1/Q2/Q3 approved by Craig, 2026-11-03; independent SPEC security review closed, 2026-11-03; implemented; acceptance passes on local all-in-one and split stacks (§8). Not Built: no gate run, and the G01–G20 proof is partial (§8).
> **Later refusals:** [p8/11](../p8/11-view-check-gaps.md) adds three: a `$source` path that misses its source's result shape (`VIEW_SOURCE_PATH_INVALID`), a record block outside `kn.record-detail`, and an unbounded `timeBucket`.
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, kn-dev.
> **Security annex:** [current-read, cross-scope inputs, writer order and realtime proof map](29-security-contract.md), independent SPEC review closed; runtime proof pending.
> **Amended by [p2/41](41-admin-as-views.md) (2026-11-06):** admin screens are views. It adds `area`, setup access in admission, `view` targets in the setup area with literal `params`, the `$message` binding, and blocks with `bundle: setup` in a `view` placement. Views of area `setup` take narrower watch rules (annex §5). Its security review covers these additions; the review closed above predates them.
> **Extractor:** invitation_spec_closure, 2026-11-03; this session has read the reference and MUST NOT implement Rust for this slice. **Implementer:** separate session, 2026-11-06.
> **Reference:** `kelta-io/kelta` `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.

## 1. Scope and evidence

Inventory: `core.ui-meta.page-render`, `core.ui-meta.custom-pages-app`. Their status stays
`partial`. Dependencies: approved catalog09, client10, formula16, and every security slice
built before this read path (index rule). This supplies the runtime substrate for record
pages/slots34 and builder35, without implementing either editor or slot assignment. It also
renders every admin screen (p2/41): nothing here is limited to custom pages in the app.

Users open a published custom page inside their tenant app, read bounded authorized data,
change local filters, and invoke explicit actions without hand-written page code. Authors
compose the catalog's reusable layouts and blocks; the server validates a saved definition.
The experience is a working business screen: compact tables/toolbars, stable focus and scroll,
clear per-block loading/empty/error states, keyboard-operable actions, and visible unsupported
component states. A spinner or generic not-found on a valid authorized page is a failure.

Reference evidence (paths relative to that SHA):

| Ref | Actual behavior / job |
|---|---|
| E1 | `kelta-worker/src/main/java/io/kelta/worker/service/PageRenderService.java`, `render`: tenant-scoped `ui-pages`, published AND active, optional required permission, denied/missing both empty→404; returns whole config tree plus variables/dataSources, contract2.0. |
| E2 | `kelta-worker/src/main/java/io/kelta/worker/service/PageRenderContract.java`: server passes declarative data; never executes data sources/bindings outside authorized record API. |
| E3 | `kelta-worker/src/main/java/io/kelta/worker/service/UiPageConfigValidator.java`: descriptor existence, full nested pointers, source names, bounded12 sources/200 rows/depth32; undeclared bindings were warnings for half-authored pages. |
| E4 | `kelta-ui/app/src/pages/PageBuilderPage/widgets/renderTree.tsx`, `renderTree.visibility.test.tsx`: descriptor dispatch; unresolved/false visibility hides runtime subtree; editor remains visible. |
| E5 | `kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/PageRenderV2ScenarioTest.java`: real persisted variable/source/tree round trip. `PageRenderAuthzScenarioTest.java`: real permission-grant200 versus denied404. |
| E6 | `e2e-tests/tests/end-user/custom-page.spec.ts`: user navigates custom app URL, but its content assertion accepts spinner/not-found. This is weak evidence, not success behavior to preserve. |

Next sources inspected: `ROADMAP.md` UI architecture; specs09,10,16 and14; protocol
`460944d450059d44914ebe9cebc256e4206d40fe` `schemas/ui/component.v1.schema.json`,
`ui-route-target.v1.schema.json`; SDK-web `f0a0e98996acce97e66c8f5f19aa606cd5948ffd`
`packages/{ui,blocks}/src/descriptors/`; shell `3538e73a99d30d215536867a2ce61ab64088f534`.
These are inspected checkout identities, not a claimed new qualified distribution.

Existing contracts have `component`/`redirect` targets, no `ui-views` schema, no `view`
placement, code-only `kn.button`/`kn.section`, and no view-runtime package. Do not mistake
catalog09 descriptors for completed29. Protocol-first changes and descriptor/version/bundle
checks must precede runtime work. Existing `kn.record-list` keeps its declared routes and props;
this slice cannot silently invent a second record-query API inside that block.

## 2. Observable rules

| Rule | Required behavior |
|---|---|
| R1 | `ui-views` is tenant CONFIG metadata with unique natural key `name`. Authorized authors create/read/PATCH/delete it through ordinary JSON:API and existing config graph/history/provenance. Name collision409; foreign-tenant UUID has no access. `area` is `app` (default) or `setup`; a `setup` view renders only with setup access (p2/41). |
| R2 | End-user render reads only published AND active definitions the current caller may view. Unknown, unpublished, inactive, foreign and denied views produce the same404 `VIEW_NOT_FOUND` envelope, no title/tree/source/permission detail. Unauthenticated401 remains401. |
| R3 | Per-view admission runs in Core on EVERY render request, including direct API and bookmarked URLs; shell boot or menu hiding is not authority. A render never carries record data, credentials, serialized grants, or general catalog descriptors. |
| R4 | Render returns one coherent definition from the live row and the row's version, no old/new tree mixture; the version is correlation, so a SQL edit still renders (p2/41). Conditional reads authorize BEFORE returning304. Private no-store responses; no cross-user/service-worker/shared definition cache. Existing14 fail-closed403/503 is not disguised as missing404 or served from stale state. |
| R5 | Server validation is the authority for create/PATCH and explicit validate. It checks closed structure, unique node/source/action/state names, descriptor existence and `view` placement, declared slots/events, required/unknown props, binding positions, formula types/dependencies and configured limits. Errors have stable code and JSON pointer; invalid mutation changes neither history nor events. |
| R6 | Valid drafts can be saved before cross-reference resolution, with explicit diagnostics; invalid structural/schema/security forms cannot. Publishing requires zero errors/unresolved references and current compatible catalog. Published edits revalidate. No half-valid published view is returned. |
| R7 | Nodes dispatch only to compiled registered components by key/version, never metadata-selected URL/code import. Unknown/missing/incompatible runtime component shows an accessible visible placeholder at that node and siblings keep working. Normal writes reject unknown components; placeholder covers actual version skew/uninstall/recovery, not a validator bypass. Narrowed by spec p4/08 C10: a node also dispatches to a module component whose ref comes from the tenant's UI manifest, passes the loader's checks (p4/08 Annex D, L1–L6) and names a registered version; a view's metadata still never selects a URL or code. |
| R8 | Per-node error boundary and pending state retain surrounding page, focus and other successful blocks. Error text omits raw payloads/records/tokens/stack traces. Retry repeats only the failed safe read; mutation retry requires explicit user action and existing API concurrency/idempotency contract. |
| R9 | Collection query and route-record data sources use the ordinary tenant SDK/Edge APIs, existing row/object/field policy, caller-specific schema and pagination. Being allowed to view never grants access to source data or actions. Source errors never fall back to privileged server rendering. |
| R10 | Consumer sources are lazy by enabled visible consumers; explicit control sources are specified in §3. Both are bounded and deduplicated by canonical input within one mounted view/principal/tenant only. Dependency changes cancel obsolete requests; old completions cannot overwrite new route/filter state. Changing tenant/principal clears state, subscriptions and data before paint. No all-pages fetch or implicit consumer-source eager prefetch. |
| R11 | Bindings use a closed data language; expressions use the existing versioned formula WASM semantics, never JS/eval/template execution. Missing/denied data stays missing; errors are typed, not coerced into authorization or unlimited queries. Visibility is presentation only and must resolve strictly boolean true to mount a subtree; hidden subtree starts no consumer-data source/action/side effect. Explicit control reads follow §3 scheduling. |
| R12 | Explicit event→action wiring is validated against descriptor payload schema. Navigate resolves tenant route IDs; dialog/state/toast are local; submit uses existing SDK form operations. No mutation from mounting, reading, formula evaluation, visibility change or automatic source refresh. Pending actions prevent accidental duplicate activation. |
| R13 | All remote actions use the same signed-in caller and existing API policy/concurrency rules; no arbitrary URLs, headers, bearer values, SQL or code in metadata. Unknown/uninstalled module/service/flow adapters fail closed with actionable capability unavailable. Registered adapters preserve their authoritative permission and timeout checks. |
| R14 | Configuration updates use existing transactional outbox/config-change lifecycle. Connected shells invalidate affected definitions and re-fetch with authorization; missed event recovery/version mismatch cannot retain a forbidden tree past the 10 seconds of annex §5's uncertain events. Losing auth/session or receiving authoritative view404 unmounts old content, clears sources and dialogs. Changes converge within existing14 five-second healthy bound; no request-fill grace. |
| R15 | Stable node identities derive deterministic test IDs; view names cannot inject selectors/HTML. Browser back/forward, deep links and refresh preserve route parameters and focus semantics. Layout uses catalog tokens/density; no view-defined arbitrary CSS/HTML/JS. Labels may be escaped tenant-authored text or i18n references; generated chrome is translated. |
| R16 | Render contract and component majors are explicit. Old valid views remain renderable after compatible catalog updates. Breaking components coexist with the old major and a packaged pure upgrader; upgrading is an explicit reviewed definition change with optimistic concurrency/history, never a background rewrite. |
| R17 | Validation and runtime enforce documented finite byte/node/depth/source/action/expression/query limits with bounded work. Boundary values accepted, over-limit rejected with413 or422 and exact pointer; no silent truncation, dropped sources or pagination widening. Runtime enforces limits again on skewed/malformed server data. |
| R18 | View route targets compose with existing route permissions (intersection), in the `app` and `setup` areas (p2/41). This slice supplies a generic seeded custom-page entry and target schema/resolution; route administration, arbitrary route writes, external targets and live navigation editing remain33. Views do not add a second router or bypass shell boot. |

## 3. Concrete contract (product approved; SPEC security review closed; runtime proof pending)

### Metadata, admission and render

`ui-views` attributes: `name` (exact existing `ui-routes.name` grammar: `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, maxLength100), `displayName`, `description`
(nullable), `active` (defaulttrue), `published` (defaultfalse), `requiredPermission` (nullable
existing system-permission key), `definition` (object). Use existing audit, ETag, config
version, graph/provenance and history conventions; do not duplicate them inside definition.
Authoring needs `CUSTOMIZE_APPLICATION`; read authoring/config diagnostics requires `VIEW_SETUP`
and ordinary config permissions. Render requires authenticated tenant membership plus current
requiredPermission if supplied, AND enclosing route permission. Null restriction means any
signed-in tenant user, never anonymous. Permission references must exist, not arbitrary strings.
An ordinary data grant never authorizes authoring a view. No secret or credential-valued props.

Proposed `GET /api/ui-views/{name}/render` returns JSON:API resource type `view-renders`, id=name,
attributes `{contractVersion:1, viewVersion:<existing immutable config version>, area, definition}`.
`definition` comes from the live row, never from the version `viewVersion` names: a row changed
by SQL moves no version, and it must still render (p2/41 → Direct database updates).
This is a distinct explicit render route, not generic config GET masquerading as member access.
Expose it in protocol OpenAPI and route-policy derivation. Resource lookup/admission and payload
construction share one authoritative snapshot per14; render cannot retrieve config before
admission then accidentally return it after a failed check. Every response including error has
private no-store. No existence-distinguishing detail in the five missing/denied states.

Proposed `POST /api/ui-view-validations` creates a nonpersistent `view-validations` result:
request attributes `{definition, published}`; response201 attributes `{valid, diagnostics}`.
Diagnostics `{severity:error|warning, code, pointer, message}`; no raw record/source values.
Authoring permission required; saving uses the exact same validator. Expected422 write errors
`VIEW_INVALID`, per-error `source.pointer` rooted `/data/attributes/definition/...`;
unknown/undeclared event/source/slot uses specific diagnostic code, not an exception string.
`413 VIEW_TOO_LARGE` is input byte limit; unsupported contract version422
`VIEW_CONTRACT_UNSUPPORTED`; schema violations422 `VIEW_INVALID`; duplicate name409 follows
existing generic duplicate-config behavior, with no new parallel exception mapping.

Generic seeded route: `/app/views/:view`, target `component` ref `shell.view`, param
`name: {"$route":"view"}`. The shell component resolves the same admitted render endpoint;
there is no unguarded component-only renderer. Static package routes may target
`{kind:"view",ref:"<ui-views natural key>",params?:{<name>:<literal string>}}`; `ref` is a
restrict graph edge, and the view reads `params` with `$route` (p2/41 C3). A route of another area
may not target a view of area `setup`. A shared resolver
is used for both. This avoids requiring33's writable route editor to land before29. Tests must
cover both paths eventually; static target fixtures are installed through ordinary packages
owned by the acceptance deployment, not a private backdoor or runtime-only test endpoint.

### Definition, bindings and catalog integration

Example (recommended grammar, not an already published protocol):

```json
{"schemaVersion":1,"state":{"showDetails":{"schema":{"type":"boolean"},"default":true}},"sources":{},"actions":{},"nodes":[
 {"kind":"component","id":"heading","type":"kn.page-header","componentVersion":"1.0.0",
  "props":{"title":"Work queue"},"slots":{},"events":{}},
 {"kind":"component","id":"details","type":"kn.section","componentVersion":"1.0.0",
  "visible":{"$state":"showDetails"},"props":{"title":"Details"},"slots":{"children":[
   {"kind":"text","id":"hint","value":"Choose a record to inspect its details."}
  ]},"events":{}}
]}
```

All maps closed except named maps; names use `[a-z][A-Za-z0-9]*`, node IDs
`[A-Za-z][A-Za-z0-9_-]{0,63}`, unique across the entire view, text nodes included. Nodes
are component or escaped text; slot cardinality from descriptor. Text has no HTML mode.
Literal values are JSON. Binding tags are exactly one of `{ "$route":"param" }`,
`{"$message":"key","values":{...}}` (text props only; p2/41 → Copy),
`{"$state":"name"}`, `{"$source":"name","path":["data",0,"attributes","name"]}` or
`{"$formula":"<existing formula grammar>","inputs":{<local name>:<nonformula binding>}}`
(`inputs` may be absent for constant expressions). Paths are bounded own-property segments,
never prototype/constructor access. No property named `links`/`relationships` is accepted
inside an attribute subtree (JSON:API11): a rule about the definition's own member names, since the
definition is itself an attribute. A path segment is a value, so it breaks no such rule; a path
still names `relationships` at one place only, to read a record's to-one reference id
([p8/20](../p8/20-reference-id-bindings.md) R1), and never `links`. Unknown binding tags fail validation.

Only descriptor props marked `x-kn-bindable` accept bindings; literal-only props stay literal.
Binding's resolved value must validate against the original prop schema at runtime. Defaults
apply only to absent props, never override explicit null; wrong type produces node-local error.
Visibility is a separate boolean-or-binding node member, not injected into each props schema.
Its sibling `visibleWhen` (kn-dev spec [p8/24](../p8/24-conditional-record-blocks.md)) is a
formula over the enclosing record block's record, not a binding; both must hold.
State is typed serializable page-local data as specified below; no tokens/user/grant mutation. Formula context
and allowed functions must be explicitly added to the shared16 protocol/compiler, with same
AST/type/runtime/budget rules in Core validation and WASM. Recommended context: explicit named
`inputs` only, inferred from route strings, typed state and caller-schema source fields; those
names become ordinary16 field identifiers. No ambient globals, dotted traversal, hidden grants
or ad hoc functions. For example `{"$formula":"show = true","inputs":{"show":{"$state":"showDetails"}}}`.
Input names/dependencies are checked at publication; numbers use16 exact-decimal wire types,
not JS-float conversion. Missing/denied inputs cannot become present via a formula and visibility
errors stay hidden with a local diagnostic. Constant formulas need no new context syntax. Do NOT pretend record field formulas
already expose arbitrary `$source`/`$state` contexts. Binding dependency graph is acyclic;
missing references are draft diagnostics, cycles always errors.

Catalog09 changes: allow placement `view`; opt in only components actually safe as declarative
nodes, starting page/page-header/section/grid/stack/table primitives/text-slot/button and the existing data
blocks. Update descriptors, generated catalog snapshots, TypeScript prop correspondence,
placement/version checks, and Core package validation together. Do not mark every React export
view-safe; provider/hooks/router-only components stay code-only. Runtime uses build-generated validators/defaults and a small
compiled registry/compatibility stamp, not author-only `propsSchema`/palette descriptors.
Effective catalog includes immutable compatible version information; server/client skew fails
per-node rather than loading untrusted code. No third-party code execution before Phase4 host.

`data-testid` wrapper `view-node-<node-id>` (globally unique in mounted view), root
`view-runtime`, states `view-loading`, `view-not-found`, `view-error`; node child states
`view-node-<id>-loading|error|unsupported`. Component's existing IDs remain nested inside wrapper.
A metadata `testId` cannot impersonate shell/global controls. A text binding failure stays on its text node (`view-node-<text-id>-error`), so it cannot poison siblings, even in the same component.
Error boundaries are operational
fault protection; components with render/lifecycle faults are tested in a built SDK harness,
not by enabling a production throw endpoint.

### Typed local state — technical closure proposal

Each state map entry is **exactly** `{schema, default}`. `schema` is a closed, bounded subset
of JSON Schema2020-12, not a sample value or mutable guessed type. All entries require an
explicit default that validates before saving; initialization copies the validated literal,
never invents a default from the first API result. Example:

```json
{"showDetails":{"schema":{"type":"boolean"},"default":false},
 "selected":{"schema":{"type":["string","null"],"maxLength":64},"default":null},
 "rows":{"schema":{"type":"array","maxItems":200,"items":{"type":"object",
   "properties":{"key":{"type":"string","maxLength":64}},"required":["key"],
   "additionalProperties":false}},"default":[]}}
```

The schema has one concrete type, optionally unioned with null; standalone null is allowed.
String/boolean/integer/array/object/null are supported. Integers must have finite min/max within
±9007199254740991; no unconstrained JSON `number` state. Exact decimal business values use
string constrained by the inlined shared16 decimal-wire schema plus annotation
`x-kn-formula-type:"NUMBER"`. This one proposed annotation selects the formula context's type;
it does not change JSON Schema validity. Publication permits it only with the shared decimal
wire constraints (or statically supported narrowing), never arbitrary text or JS-number coercion;
Core and WASM use16's exact parser and overflow/budget diagnostics. The schema subset and this
annotation must be added to the protocol's closed keyword allowlist together; do not introduce
an unregistered `format` name. Date/date-time formats use16's existing typed conversion. Strings require finite maxLength;
arrays require one homogeneous items schema and finite maxItems, no tuples/sparse holes;
objects require properties, required subset and additionalProperties:false recursively.
No external/recursive refs, conditionals, coercion or schema defaults. Missing optional object
members stay absent; null is not absence and is accepted only where schema explicitly permits.
All schema/value recursion counts toward existing view depth/byte budgets. `__proto__`,
`prototype` and `constructor` are forbidden in all binding-accessible named maps and paths.

For one mounted view version, schemas and declaration identity are immutable. `setState`
atomically replaces one entire value: first resolve input under the current principal/view
and source generation, then validate against that entry's frozen schema, then commit. No
partial object merge, array widening, string-to-number conversion, fallback-to-default or
implicit property creation. Failure leaves old value and source subscriptions unchanged and
shows a safe local action diagnostic `VIEW_STATE_INVALID`; it never submits a request.
Publication checks static assignability, so literal or definitely wrong binding types are
refused, while runtime validation still covers source/route races and malicious responses.
`$route` is string-or-missing and cannot change state schema or initialize it implicitly.
A new compatible/incompatible view version remounts with its own validated defaults; preserving
state across an author edit is not implicit. Client schema freezing is integrity/UX, never
authority: existing record APIs remain authoritative.

### Control reads, visibility and lazy consumer scheduling — technical closure proposal

A source has explicit `activation:"control"|"consumer"` (consumer default). These are **read
scheduling modes**, not permissions. Initially only read-only `query` and `record` sources may be control sources. Module/service/flow
actions cannot be controls or become implicit mount work. Both call the same ordinary caller-bound SDK and obey
all source/page/concurrency/timeout budgets; neither may mutate or bypass FLS/row/object rules.

1. Control sources form a DAG whose inputs may depend only on route/state and other control
   sources. They start once the view is admitted and their input dependencies resolve, even
   if all eventual visual consumers are hidden. This is the author's explicit declaration
   that these bounded reads decide presentation; no arbitrary hidden prefetch is inferred.
2. Visibility may depend on local state/route/constants or **control** sources, directly or
   through formula inputs. A consumer source in visibility, including its own guard, is a
   validation error `VIEW_VISIBILITY_SOURCE_MODE`, in drafts too; it is never treated as
   missing=false forever or promoted to an implicit eager read. A control source depending
   on a consumer is `VIEW_CONTROL_DEPENDENCY`.
3. Resolve ancestor guards before mounting descendants. Pending control inputs show safe
   node pending chrome without mounting content; resolved strict true enables the subtree.
   False/missing/null/error hides it. Denied/failed controls produce a safe view-level
   `view-control-<name>-error` diagnostic, so an all-hidden page does not silently spin.
   Diagnostics contain no source value, privileged metadata or raw response text.
4. An enabled mounted consumer starts exactly the dependency closure of its referenced
   consumer sources, once per canonical input/principal/tenant/view generation. Hidden
   consumer data sources stay inactive unless independently required by another enabled
   consumer. Hiding a subtree removes its holds; when no other live hold remains, abort its
   pending reads and ignore late completions. Control reads may remain active because their
   independent declaration is the hold. No implicit polling or all-pages expansion.
5. Build and validate the complete binding/source dependency graph, including every filter,
   record ID and formula-input edge. Reject self/indirect cycles `VIEW_SOURCE_CYCLE`, even
   when an initial value would appear to break the cycle. User-triggered setState is a later
   event, not an automatic source-completion action; mount/refresh never invokes it. Every
   dependency change invalidates old work before scheduling new work within the original
   remote-read deadline. An unavailable prerequisite cannot widen a query or become unfiltered.

The cycle checker distinguishes **node enablement** from **rendered data**: dependency edges
are parent-enable→child-enable, control-value→guard-enable, enabled-consumer→source-start,
source-value→dependent-source-start, and source-value→rendered-prop. A rendered-prop edge does
not feed enablement unless explicitly used in a guard (which only controls may supply).
Control-source start has a view-admission/route/state hold, never a descendant-consumer hold.
This prevents mistaking an ordinary pending data render for a dependency cycle while still
rejecting genuine source/enablement loops. The graph includes hidden branches; no current
boolean/default value can justify skipping validation of an edge.

Thus "hidden subtree starts no source read" means **no consumer-data read solely for that
hidden subtree**. Explicit control reads are the documented, bounded authorized exception,
necessary for source-backed visibility; marking a source control is not an authorization
claim. Example: a control source reads an allowed one-page feature/status record; a formula
compares that typed status; only when true is a separate record list fetched. This preserves
the reference data-backed visibility job without an impossible lazy-read deadlock. The runtime
must retain explicit loading, empty, denied and error states, not silently substitute false
for a still-pending read. These semantics remain a technical proposal for independent review,
not a newly approved product choice.

### Sources, actions and bounds

Collection source `{kind:"query", collection:<metadata key>, select:[<field keys>],
filter:<existing SDK typed filter with value bindings>, sort:<SDK sort>, pageSize:<bounded>,
activation:"consumer"|"control"}`;
record source `{kind:"record", collection, id:<literal-or-binding>, select, activation}`.
Activation defaults to `consumer`; limits/select/sort/collection names are literal validated
metadata, never dynamic URL fragments. Source dependencies arise only from recognized binding
positions (`id`, filter values and formula inputs within those), not an unused source-input map. Do not
concatenate raw query strings. The definition never supplies tenant origin or credential.
Reads consume current caller-specific schemas; unreadable field never appears in source scope.
Only one page requested; navigation reuses SDK pagination links validated against same tenant
origin. Source DAG supports bounded inputs/dependency cancellation, not implicit polling loops.

Typed extension adapter kinds `module`, `service`, `flow` have protocol-registered action/port
IDs and declared input/output schemas and permission contracts. This slice defines registry
interfaces, missing-capability validation/runtime behavior and tests; installing modules,
service ports and flow engine belongs to their owning slices. There is no fake successful
adapter and no raw network URL escape. An installed flow run is a user action, never a GET
source or automatic mount side effect. See Q2 for the explicit roadmap reconciliation. Spec
p3/12 C13 registers the `flow` adapter's one operation, `flow.launch`, with a literal flow name
checked on save.

Action forms: `navigate {routeId,params}`, `setState {name,value}`, `openDialog {nodeId}`,
`closeDialog {nodeId}`, `toast {message,severity}`, `submitForm {nodeId}` and registered
`invoke {adapter,operation,input}`. Event bindings list action IDs in order; stop on first error.
No loops/recursion/dynamic action names; each activation carries current view/principal generation.
Navigate is tenant route resolution, not `window.location` or metadata URL. Dialog open/close
preserves accessible focus trap and returns focus to trigger; success toast only after confirmed
success. Failed mutation preserves editable values and shows Retry/Cancel, never auto-resubmits.

Proposed initial runtime settings (tenant overrides bounded by platform ceilings), all documented
and validated by config schema: `ui.views.max-bytes`262144; `max-nodes`500; `max-depth`32;
`max-sources`12; `max-actions`64; `max-source-concurrency`4; `max-source-page-size`200;
`max-binding-segments`16; `source-timeout-ms`5000; `max-actions-per-event`8. Existing API limits
and formula16 budgets still apply, smaller bound wins. No new setting may widen existing query,
remote-call or authz convergence limits. Budget measures decoded UTF8 request bytes including
wrapper; tree limits measure all slots/text descendants. A dedicated review must confirm this
fits shared HTTP limits, formula WASM budget, CSP and shell performance baseline.

### Update, revoke, upgrade and cancellation security

No local/sessionStorage view definitions or source results. Cache, if any, is private in-memory,
keyed by tenant+principal+view+version and cannot answer while authorization is invalidated.
NATS event is Core outbox; shell uses authenticated realtime invalidation and manifest/version
recovery, never a second browser NATS client. A generation captured before source/action start
must still match before DOM/state commit. Route leave/principal change/revoke aborts sources and
ignores late promises; action already committed server-side remains ordinary ambiguous-response
semantics, with no automatic retry. Browser visibility is never a grant.

Existing route14 deadlines and no stale fallback remain. Server cannot retract bytes already
read by an authorized person; security claim is no new unauthorized render/source/action plus
bounded live unmount after revoke, not memory erasure. Internal14 races need explicit tests:
authorized read vs grant invalidation ticket, update version vs re-fetch, disconnect/recovery,
principal switch vs late source and late mutation response, conditional GET vs revoke.

Proposed major compatibility: retain old catalog key/major and compiled renderer; new breaking
major gets a distinct key (for example generic `kn.section.v2`, not a tenant/app special case).
Node's componentVersion records authored version; only same-major compatible descriptors may
render it, never silently latest-major. Craig approved the distinct-key retained-major policy in Q3 on 2026-11-03. Exact protocol
encoding and operational retained-major bounds remain technical review obligations. Pure packaged upgraders transform definition JSON only, bounded/no I/O/no eval;
preview returns new definition+diagnostics, applying uses ordinary ui-views PATCH+If-Match,
validated and recorded in history. Builder35 consumes this API, not a parallel migration engine.

## 4. Deliberate changes and exclusions

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `ui-pages` and bare2.0 envelope become `ui-views` plus JSON:API render resource; no legacy URL/API compatibility promise (guiding rule1). Same published custom-page and deny404 jobs retained. | yes | §5; evidence E1–E6 |
| C2 | Server validates publication against actual descriptors and typed formula context; unresolved draft bindings are diagnostics, not silent null/partly working published pages. | yes | §5; evidence E1–E6 |
| C3 | Existing formula16 WASM replaces reference binding/visibility coercion. Strict boolean visibility, bounded work, safe typed adapter registry and no dynamic JS. | yes | §5; evidence E1–E6 |
| C4 | No spinner/not-found accepted for successful page; node errors/unknown types remain visible with surrounding content. No silent source truncation above limits. | yes | §5; evidence E1–E6 |
| C5 | No server-side record preload or privileged render cache; ordinary SDK policy remains authoritative. Defaults/limits are settings/schema data, not customer-specific code. | yes | §5; evidence E1–E6 |
| C6 | Route writes/editor33, record-page assignment34, palette/inspector/history editing35, themes23, Phase3 flows and installed module/service runtime4 remain owned there. This slice exposes their typed integration contracts, not placeholder implementations. | yes | §5; evidence E1–E6 |

Not ported: reference bare-envelope/whole-config duplication, arbitrary JS expression modes,
permissive unresolved-reference publish behavior, weak custom-page e2e accepting perpetual spinner.
Evidence E1–E6; these are explicit behavior changes, not parity omissions hidden as success.

## 5. Resolved product decisions and required implementation proof

Craig approved all three selected recommendations on **2026-11-03** via the async review
response. These choices are settled and are not reopened. Independent SPEC security review closed at `7e86ef83890fb82eecc1bc40029ec24fef8d8bb9` on
2026-11-03; G01–G20 runtime proof remains pending; no runtime implementation or deployed acceptance is implied. This extractor remains
prohibited from implementing Rust for29. Approved17 decisions are unchanged.

| Decision | Approved choice / reason | Alternative not selected / technical consequence | Status |
|---|---|---|---|
| Q1 Publishing and permission | Keep explicit draft/published+active and one optional existing system permission; unrestricted still authenticated. Render denied404; drafts unresolved allowed but cannot publish. This preserves reference jobs with minimal authority surface. | Per-view profile/role ACL model adds a new policy/config graph and revocation matrix; defer to a separately approved need. | Approved by Craig, 2026-11-03 |
| Q2 Extensibility/first deliverable | Ship collection+record reads and local/form actions now, typed registered module/service/flow invocation only when owning capability installed. Flow execution is explicit action, not on-load source. Every unsupported adapter is validation error when publishing and visible failclosed on skew. | Requiring all roadmap adapters before29 blocks34/35 on Phase4; auto flow-on-load creates mutation and authority ambiguity. Recommendation narrows delivery sequencing, not silently deleting jobs. | Approved by Craig, 2026-11-03 |
| Q3 Compatibility/upgrades | Preserve old majors by distinct component key and compiled implementation, explicit pure upgrade preview+ETag PATCH; no automatic persisted upgrades. | Versioned compound catalog identity would alter09 natural-key/reference design and require a broader protocol migration. Exact key/semver and retained-major operational budget need reviewer agreement. | Approved by Craig, 2026-11-03 |

Required implementation contracts and proof before Built: protocol JSON Schemas/OpenAPI/error registry and
cross-language golden validation corpus; Core per-view admission on published raw/config reads
vs render route;14 current-subject/revision/no-store/304 proof; exact formula16 view context and
WASM execution/memory limits; catalog-safe view placements/descriptor major bumps; coherent
catalog+definition validation snapshot; compiler/component registry release skew; how authenticated
realtime invalidates arbitrary view grants; source/action adapter ownership/capability registry;
source cancellation and tenant/principal switch proof; budget/performance/a11y baselines.
Writer/read admission invariant to implement and prove: every ui-views create/update/delete, publication,
activation or permission change must participate in the same ordered per-tenant security-metadata
fence and transactional authoritative authorization-head advancement as14/17, before business
row locks; publish its config event only through that transaction's outbox. The render reader
acquires the matching shared fence before loading view/access facts and current-subject proof,
then constructs one admitted version under14's normal ticket/head/epoch guard. Catalog install,
remove, placement and relevant permission-definition writers need the same audited treatment.
Neither a payload version nor browser-generated stamp substitutes for authoritative admission.
If definitions are SQL-loaded per render rather than bundled, the reviewer must prove their
snapshot/revision relation and current tenant binding; raw generic config reads are not that
proof. No privileged request-fill or stale grace is allowed. Exact SQL/Rust API is the separate
implementer's job, after this semantic security contract is reviewed.

These are concrete missing contracts, not claims existing source already implements them.

## 6. Test map and acceptance status

New suite `acceptance/ui-runtime/`, all cases `forSlice('p2/29')`. It is deliberately absent
from the closed implemented-platform cohort and Phase1 gate; no frozen snapshot/hash/count is
refreshed to include it. Discovery/typecheck is validation of draft cases, not passing runtime.
No arbitrary environment variable may turn a missing29 implementation into a skip once the
slice is selected. The suite uses ordinary authenticated author APIs and real shell/OIDC; no
browser route mock can count as deployed authorization evidence.

| Rules/change | Case / location |
|---|---|
| R1,R2,R3,C1 | `contracts.spec.ts`: published render exact JSON:API, unknown/draft/inactive uniform404, member permission404, direct member allow, foreign tenant isolation |
| R4,R14 | `runtime.spec.ts` live edit and open-member restriction; conditional-read revoke and coherent version/update races: internal Core race suite + deployed multi-process authz cohort extension, required before Built (review blocker, not an invented passing fixture) |
| R5,R6,R17,C2 | `contracts.spec.ts`: invalid node/prop/duplicateID/slot/binding diagnostics, immutable typed state defaults/setState assignability/external-ref refusal, consumer-in-visibility/control-dependency/cycle refusal, incomplete draft vs publish, byte/tree/source limits |
| R7,R8,C4 | browser working layout/unknown-skew/node fault: `runtime.spec.ts` normal page; SDK built-runtime fault/skew harness required (internal list below) |
| R9,R10,R11,C3,C5 | `runtime.spec.ts`: typed-state event/visibility, explicit control-read enabled guard versus hidden consumer no-fetch, constant formula visibility, denied-source no data escalation; SDK cancellation/dependency-race suite required |
| R12,R13 | `runtime.spec.ts`: keyboard state event action, no mount mutation, metadata URL/eval rejection in contracts |
| R15,R18 | `runtime.spec.ts`: deep link/refresh stable node identities, keyboard/focus, dense responsive layout; packaged static view-target fixture needed before Built |
| R16,C6 | catalog major coexistence/upgrader preview/concurrent apply: SDK/Core protocol golden and integration tests required before Built; Q3 approved 2026-11-03; technical contracts/tests remain |

Internal required tests (names are required implementation obligations, not existing tests):
Core `view_render_denied_equals_missing`, `view_render_admission_snapshot_races`,
`view_validate_catalog_revision_race`, `view_validate_budgets_and_pointer_corpus`;
SDK `view_sources_generation_cancellation`, `view_visibility_starts_no_hidden_sources`,
`view_state_frozen_schema_atomic_replace`, `view_control_reads_dependency_order`,
`view_source_visibility_cycle_rejected`,
`view_error_boundary_preserves_siblings`, `view_unknown_major_visible_placeholder`,
`view_formula_budget_conformance`, `view_principal_switch_clears_before_paint`,
`view_remote_action_never_autoretries`, `view_upgrader_pure_concurrent_etag`;
shell `view_target_route_permission_intersection`, `view_realtime_gap_revocation`.
Actual acceptance fixture provisioning for subject-specific grants, denied sources, published
view mutation and static package targets must be reviewed before claiming complete test coverage.

## 7. Contracts touched / implementer handoff

Protocol-first: add `schemas/ui/view.v1`, binding/source/action/render/validation schemas,
config `ui-views.v1`, OpenAPI render+validate, route-target `view` graph reference, component
placement `view` and explicit safe opt-ins, error vocabulary, formula-context and adapter schemas.
No released file is asserted changed by this draft. Then separate implementer session builds
Core validator/admission, SDK view-runtime, shell resolver/registry+realtime, and approved
catalog changes, with internal races and real black-box cases. Coordinate09 descriptor bumps
and CSP/Trusted Types/bundle-budget checks; no descriptor download to end-user bundle.

Update inventory notes (statuspartial), specindex29 link, new suiteREADME mapping and CI
TypeScript/discovery, protocol/SDK/Core/shell guides only when each owning change lands. No tags,
release, frozen implemented milestone expansion, built marker, or integration success inferred
from this PR's green static CI.

## 8. Implementation record

Implemented on 2026-11-06 in kn-protocol, kn-sdk-rust (the UI-input fence), kn-core, kn-sdk-web
and kn-shell. These are the places the build settled a question the sections above left open,
or departs from them. The annex departures need the security reviewer's eye, because they were
decided after the SPEC review closed.

**Departures from the annex**

- **No lifecycle-published view-input bundle.** The annex has C, L and G published in a complete
  bundle beside the authorization bundle. Render and validation read C, L and G fresh from SQL
  under the held fences instead, and keep the check that R equals the installed generation. A
  fresh read under the fence cannot be older than the writer it waited for, so no bundle can go
  stale, and there is one less cache to broadcast (rule 3). G18's bundle race has no subject here.
- **Heads move by SQL trigger** (kn-core migration `0023_ui_views.sql`), once per transaction, in
  the writer's transaction. A writer cannot change an input and leave its head behind, and a row
  edited by SQL moves its head too.
- **A settings-service write of a tenant `ui.views.*` value carries no proof evidence.** It takes
  the fence and the trigger moves L, but only the record route refuses a value above the ceiling.
  A value that arrives another way is clamped at read: the effective limit is always
  `min(tenant request, platform ceiling)`.
- **The UI-input fence is not first.** The annex puts it before every other lock, but p2/20's
  export guards landed since, and kn-db takes them first. Every writer's order is export, UI input,
  metadata: a second order could deadlock through the export lock's waiter queue. A view write is
  a config write, so it declares its export footprint in its preparation
  (`ViewWriteAuthority::begin_with_export_guards`). Tenant provisioning takes no export guard,
  because no export sees a tenant before its commit.
- **The server does not re-admit a view watch.** Any relevant event retires the watch with
  `view.invalidated`; the client subscribes again under a new subscription id, and that
  subscription is admitted as new. The watch is registered before its admission, so an event that
  crosses the admission still ends it.
- **No all-tenant UI operation exists,** so the annex's tenant-creator and all-tenant fence rows
  reduce to one rule: tenant provisioning takes UI SHARED before its first metadata guard.

**Settled here**

- `definition` is plain JSON in the collection, so the save hook reports exact pointers:
  `422 VIEW_INVALID`, one error per diagnostic, `source.pointer`
  `/data/attributes/definition/...` and `meta.diagnostic`.
- `ui-views` joins the kernel set of `reserved_segments`, so `/api/ui-views/{name}/render` is its
  own route and not a record path.
- The `404` envelope is `{status, code, title: "Not Found", detail: "View not found"}`, with the
  caller's own path in `meta`.
- Components gain a `bundle` field. The catalog's `setupGrade` flag is left to p2/41; until then
  Core holds the non-grade list as a constant.
- A failed text binding shows its fault on the text node, not on the nearest component: finer, and
  its siblings in that component stay. The `404`'s `Cache-Control` through the edge is `no-store`,
  which covers `private`; Core itself sends `private, no-store`.
- No source adapter is registered yet, so an adapter source fails `VIEW_ADAPTER_UNAVAILABLE`.
- The end-user JavaScript budget rises to the measured 756,464 plus 4%, 786,723 (spec p2/09a D9):
  the shell's view watch and the SDK's form controls and block messages. The runtime is a lazy
  chunk outside the walk.

**Proof**

The required Core cases pass against real Postgres and NATS: `view_render_denied_equals_missing`,
`view_render_admission_snapshot_races`, `view_validate_catalog_revision_race`,
`view_validate_budgets_and_pointer_corpus`, `view_admission_setup_bit_in_one_statement` and
`render_reads_the_live_row`. That is not the whole G01–G20 map: the cases prove the fence order,
the live read and uniform refusal, not mixed-version deployment or full-resync races.

All 40 `forSlice('p2/29')` cases of `acceptance/ui-runtime/` passed, twice in a row, on 2026-11-06:
the all-in-one test stack from Core `8c08bed`, kn-sdk-rust `57835d1` and kn-shell `a85535a`, in a
local build (kn-identity, kn-edge and kn-notify patched onto those sources).

The same 40 cases passed, twice in a row, on 2026-11-06 on the split test stack with its two
`kn-core` replicas, from locally built images of the merged pins: Core `8c08bed`, kn-identity
`03ddfb9`, kn-edge `1efca5b`, kn-notify `72bdf81`, kn-shell `a85535a` and `kn` at kn-dev #345,
each on kn-sdk-rust `57835d1`. Fixtures ran from a fresh stack. During the run, authorization
convergence closed requests and then cleared: 110 of 2,047 calls to Core's tenant policy feed
answered `503`, the edge denied one `core.api` route check on an unusable tenant policy snapshot,
and view admission answered `503` (never `404`) six times. No error or warning appeared after the
cases finished. These windows are the fail-closed `503` the security contract requires, but no
test bounds their length.

Both runs are local evidence, not a gate run: no pinned candidate exists. Built needs the gate
and the rest of G01–G20.
