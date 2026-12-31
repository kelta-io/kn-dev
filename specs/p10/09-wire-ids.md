# P10.09 — Wire ids: typed ids on every API, event and tool surface

> **Status:** 🟡 Partly built (2026-12-17; draft spec, recommendations taken). Built: R1-R12; R13 (no code: the prefix is the type); R14-R18 for records, relationships, history and diff values (by the collection's current definition, not the version's own, see below) and record versions (`rvn_`); R19 for `_search` hits, `_aggregate` groups and the admin search resources; R20; R21-R23; R25-R26; R27 for bulk jobs (ids in a CSV go through the record API, results serve wire ids, a bad id fails its row as `INVALID_ID`); R29-R30; R31 for audit verifications and exports; R32-R33 (tenants, platform-admin grants, `/api/me` through the generic path); R35 for the module delivery and the realtime frame, R36 (frames), R37 for the run state (an event run's `$.input` too), `eventId`, record tools and record-access (not formulas), R38 (module record access), R39, R40 for kn-files, kn-identity's claim links, unlocks, sessions, password changes and the delivery commands' `userId`/`tenantId`, kn-notify's `record.id` input; R41 partly (89 properties classified, internal contracts out of the lint, baseline 1 338 to 1 075); R42 (SDK `ids.ts`, the CLI and the blocks, a biome plugin banning the UUID regex); R43; R44 (`acceptance/support/wire.ts`, `wire-ids.spec.ts`, `lint-ids.py --tests` in CI, the 42 literals fixed, collections made with an `idPrefix`). Not built: the formula and validation-rule environments' wire ids (R37; a formula that writes a reference would hand the write path a wire id), the version's own definition for old snapshots (R18; needs the collection version store), the public webhook sender and the `events` query surface (R35), kn-notify's served ids and its `record` linkage prefix (needs a stored prefix), kn-identity's connected-app secret, grant and consent ids and delivery-command resource ids (the `connectedApp` reference those three carry is `coa_…` since 2026-12-31, spec p8/06 R18a), settings and view-saved record ids (R28), the remaining `format: uuid` of `package.v1`, `event-types` and the event schemas (R41), the per-suite `idPrefix` on collection-making acceptance helpers other than `api/support/records.ts`, kn-ui-core and the shell's `encodeWireId('org', claim)` (no site builds `filter[orgNode]` from a claim today). Draft written 2026-12-15. Security slice by path: it changes `core-query`'s `grammar.rs`,
> `get.rs`, `include.rs`, `engine.rs` and `core-authz/` (`.github/security-paths.yaml`), and the
> record-access internal route. Craig reviews the spec; the reviewer bot reviews it too.
> **Repos:** kn-protocol, kn-sdk-rust (new crate `kn-wire-id`; `kn-jsonapi`, `kn-audit`), kn-core
> (`core-model`, `core-metadata`, `core-query`, `core-api`, `core-authz`, `core-events`,
> `core-realtime`, `core-search`, `core-flow-runs`, `kn-core` bulk jobs), kn-files, kn-identity,
> kn-mcp, kn-sdk-web, kn-shell, kn-ui-core, kn-dev (acceptance, inventory) · **Extractor session:**
> the session that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec
> workflow).
> **Reference:** none for the feature. Today's Kelta serves bare UUIDs. This spec reads Kelta
> Next's own id paths as audited at `origin/main` `2112f4cbd`: `core-metadata/src/resource.rs`,
> `core-api/src/{jsonapi,body}.rs`, `core-query/src/{get,grammar,cursor}.rs`,
> `core-realtime/src/protocol.rs`, `kn-mcp/src/automation.rs`, `kn-protocol/openapi` and
> `schemas`.

"Spec pN/NN" names another slice and its terms are used as defined there: p1/08 (record CRUD,
whose R5 makes a malformed id a `404`), p2/03 (include), p2/40 (JSON:API resources), p2/36
(bundles), p3/11 (approvals, polymorphic references), p9/01 (the root node's id is the tenant's
id) and p10/19 (the audit store).

## 1. Scope

Inventory rows: new `core.api.wire-ids`, `core.protocol.id-register`.

**The job.** An id that appears in a log line, a support ticket, an event, a spreadsheet or a
webhook payload should say what it names. Today every id is a bare UUIDv7: a person or a tool
cannot tell a user from an invoice, a mistaken id of the wrong type fails late (a `404` or, worse,
a successful write against the wrong record when two collections' ids are mixed up in a script),
and a polymorphic reference needs a second `type` field beside its id. A typed id carries the
type in itself and is checked at the edge.

**What this slice makes work.** Storage does not change: every id stays a UUIDv7 in the database,
in indexes, in closure tables, in Cedar entities, in tokens and in the internal buses. At every
boundary a tenant's client or code reads, an id is written `<prefix>_<22 characters>`:

- **Output.** Every record id, relationship id, link, event, audit entry, search hit, MCP result
  and SDK value is the wire form.
- **Input.** Every id a client sends is the wire form, and its prefix must be the prefix of the
  collection the id is meant to name. A bare UUID is refused (§5 Q2).
- **Prefix.** A collection attribute `idPrefix`: three lowercase letters, unique in the tenant,
  set at creation, immutable. System collections carry fixed prefixes in their package. A
  non-collection resource (a record version, a personal access token) has its prefix in a
  kn-protocol register.
- **One codec**, a new crate `kn-wire-id` in kn-sdk-rust, used by every service, by modules (through
  the SDK) and mirrored by `@kn/sdk` for the web. Nothing else formats or parses a wire id.

**Not in this slice.** Tokens' and assertions' claims (`sub`, `org_node`, `org_assignment`, `tid`)
stay UUIDs (§5 Q1). Human-readable numbers (an invoice number from an auto-number field, p2/27) are
not ids. A display id in a unique field stays a field.

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/wire-ids.spec.ts`; every
existing acceptance suite and fixture that hardcodes a UUID id changes in the same PR (R44).

## 2. Behavior

### The form and the codec

| # | Rule |
|---|---|
| R1 | **Form.** A wire id is `<prefix>_<body>`: `prefix` is exactly 3 characters of `a-z`, `_` is a literal underscore, `body` is exactly 22 characters of the alphabet `0-9A-Za-z` (in that order, ASCII order: `0` < `9` < `A` < `Z` < `a` < `z`). The whole id is 26 characters, matches `^[a-z]{3}_[0-9A-Za-z]{22}$` and is case sensitive. |
| R2 | **Body.** The 16 bytes of the UUID read as one big-endian 128-bit integer, written in base 62 with the R1 alphabet, left-padded with `0` to 22 characters (62^21 < 2^128 < 62^22, so 22 are needed and enough). Test vectors, fixed in `kn-wire-id` and mirrored in `@kn/sdk`: the nil UUID is `0000000000000000000000`; the UUID `0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6` is `02y92jMBzpuyVNAm2mKVwk`; the maximum UUID is `7n42DGM5Tflk9n8mt7Fhc7`. |
| R3 | **Canonical.** A body is valid only when it decodes to a value below 2^128. A 22-character body above `7n42DGM5Tflk9n8mt7Fhc7` is malformed (`reason: malformed`). Exactly one string names each UUID for a prefix: there is no second spelling, so a client may compare ids as strings. |
| R4 | **Order.** For ids of one prefix, string order equals the order of the UUIDs' bytes, which for UUIDv7 is creation order (the R1 alphabet is ASCII-ordered and the width is fixed). `sort=id` on the server stays a UUID sort and returns the same order a client's string sort gives. A property test checks it over 10 000 random v7 ids. |
| R5 | **The crate.** `kn-sdk-rust/crates/kn-wire-id` has no dependency but `uuid` and `thiserror`. It exports `Prefix` (validated, `Copy`), `encode(prefix, Uuid) -> String`, `decode(&str) -> Result<(Prefix, Uuid), WireIdError>`, `decode_as(prefix, &str) -> Result<Uuid, WireIdError>` and `WireIdError` with the reasons `malformed`, `wrongPrefix { expected, found }`, `bareUuid`.  A wire id is a plain `String` from `encode`; there is no `Serialize` that writes a record's bare UUID for a public surface. It is released with the SDK (CLAUDE.md → Releases), so an out-of-tree module formats ids the same way. |
| R6 | **No other codec.** A scan test (`scans::no_ad_hoc_id_parsing`, as kn-core's other scans) lists every call of `Uuid::parse_str` and `Uuid::try_parse` in the crates of §2 → Surfaces whose argument came from a request, a body, a query or a claim-free input, and fails on one not routed through `kn-wire-id` or listed with a reason (a claim, an internal header, a stored value). The TypeScript mirror has the same lint (`biome` rule banning the UUID regex in `kn-shell` and `kn-sdk-web` outside `ids.ts`). |

### Prefixes

| # | Rule |
|---|---|
| R7 | **A collection's `idPrefix`** is a string attribute, `^[a-z]{3}$`, required on create (`400 required` at `/data/attributes/idPrefix`), immutable after (`400 immutable`). It is in the collection's config-tree item and in bundles and `_define` like any attribute (spec p2/36); a git apply that changes it fails as an immutable change does. The setup editor offers a suggestion (the first three letters of the name, free letters appended on a clash) and refuses a taken one as it saves. |
| R8 | **Unique in the tenant, system collections included.** `(tenant, idPrefix)` is unique over every collection row, user and system, so a tenant cannot take a prefix a system collection holds. A clash answers `409 UNIQUE_VIOLATION` with `meta.fields: ["idPrefix"]` (spec p1/08 R26). 17 576 prefixes exist; the platform's collections take about 80 of them. |
| R9 | **System collections** carry a fixed `idPrefix` in their definition (`kn-core/metadata/system/collections/*.json` and the kernel's declarations in `core-model/src/kernel.rs`): for example `users` `usr`, `org-nodes` `org`, `org-assignments` `oas`, `profiles` `prf`, `collections` `col`, `fields` `fld`, `tenants` `tnt`, `flows` `flw`, `flow-runs` `frn`, `approval-requests` `apr`. The implementer fixes the full list in the same PR; a unit test (`core_model::kernel::tests::system_prefixes_are_unique_and_complete`) fails on a system collection without one, on a duplicate and on a prefix outside R1. A module's package declares its collections' prefixes, which count under R8 at install: a clash is `409 UNIQUE_VIOLATION` (R8) and installs nothing. |
| R10 | **Registry.** The collection registry gains a `by_prefix` index built where the registry is built, inside the `ConfigChanged` handler (CLAUDE.md rule 3): no per-pod mutation. A prefix resolves to a collection in O(1); a prefix no collection holds is a `404`/`400` as in R21 and R22, never a lookup. The authorization-backed record engine reads the user-collection prefix table from its same immutable authorized metadata snapshot (p2/14), including reference targets. |
| R11 | **The register for non-collection resources.** `kn-protocol/ids.yaml` lists every JSON:API resource `type` that serves an id but is not a collection, with its prefix: `record-versions` `rvn`, `personal-access-tokens` `pat`, `config-plans` `cpl`, `search-indexes` `six`, and so on (the implementer enumerates them from the OpenAPI files). Its prefixes are reserved platform-wide: R8's check also refuses a tenant prefix found there. kn-protocol's lint refuses a schema property that serves an id of a resource `type` the register and the system collections do not name. |
| R12 | **Events and audit ids** have prefixes in the same register (`evt` for an event's own id, `aud` for an audit entry). |
| R13 | **A root node and its tenant** share one UUID (spec p9/01 C2), so the same value is `tnt_X` as a tenant and `org_X` as a node. That is correct: the prefix is the type. |

### Output

| # | Rule |
|---|---|
| R14 | **Resource objects.** `id` is the wire id with the prefix of the resource's collection, in every JSON:API document: single, list, included, `links.self`, `links.related` and pagination links. `core_metadata::resource::resource_with` is where the id is made (it holds the collection and the stored id), and `LinkBuilder` in kn-jsonapi is given the wire id. |
| R15 | **Relationships.** A to-one or to-many relationship's `data.id` is the wire id with the prefix of the relationship's target collection. A polymorphic reference (spec p3/11 C3) takes the prefix of the collection its sibling type field names; a stored type that names no collection answers `500` (a defect: it cannot be written, R22). A reference to a record whose collection is gone (a deleted collection) is refused at delete (`409 IN_USE`, as today), so the case does not arise. |
| R16 | **A UUID-typed attribute that is not a reference** (a plain `UUID` field) is a value, not a resource id, and stays a bare UUID. The field editor says so in its help text; a tenant who wants a typed id in a field uses a reference. |
| R17 | **Audit fields** `createdBy` and `updatedBy` are reference fields to `users` and so serve `usr_…`. |
| R18 | **History and diffs** (`record-versions`, `_history`, `_diff`): the version's own id, `recordId`, `changedBy` and every reference in a `snapshot` or a diff value are wire. Stored snapshots stay as stored (UUID values inside `snapshot jsonb`, spec p2/30); the codec runs when the version is served, using the collection definition **of the version** (a field since renamed or retyped is read by the version's own definition, `collection_version`), so an old snapshot's reference still gets its target's prefix. |
| R19 | **Query results that carry ids.** `_search` hits (`type`, `id`, and the ids in `meta`), `_aggregate` groups (a `groupBy` on a reference field returns wire ids), `meta.page` cursors (opaque: unchanged, and a cursor from before the change is `400` as for any stale cursor) and the `ETag`/`If-Match` values (opaque: unchanged). |
| R20 | **Sorting and comparing.** A client may sort and compare wire ids as strings (R3, R4). Nothing else about an id is promised: a client must not parse the body. |

### Input

| # | Rule |
|---|---|
| R21 | **A path id** (`/api/<collection>/{id}` and every sub-resource route of it: `_history`, `_diff`, `_revert`, attachments, approvals) is decoded with `decode_as(<the collection's prefix>)`. Malformed, wrong-prefix and bare-UUID ids answer `404 NOT_FOUND` as an unknown record does (spec p1/08 R5: a malformed id is a `404`, so the status never says whether a record exists), with `meta.reason` one of `malformed`, `wrongIdPrefix`, `bareUuid` and `meta.expectedPrefix`. A path id for a non-collection resource decodes against its register prefix the same way. |
| R22 | **A body id** is checked at its pointer: `data.id` of a `PATCH` and a `POST` that names one, and every relationship linkage `data.id` (to-one and to-many, `data` and relationship routes). A bad one answers `400 INVALID_ID`, `source.pointer` at the `id` member, `meta.reason` as in R21 and `meta.expectedPrefix`. A linkage whose `type` is not the field's target stays `400 INVALID_PAYLOAD` (existing); a right `type` with a wrong prefix is `INVALID_ID`. A polymorphic reference's `id` must carry the prefix of the collection its `type` names. |
| R23 | **A query id** is decoded where a filter value is typed (`core_query::grammar::typed`, for storage types `Uuid` and `Reference`): `filter[id]`, `filter[<reference field>]`, `filter[orgNode]` (spec p9/03 R16: its target is `org-nodes`), the `in` list, and the start of `ancestorsOf` and `descendantsOf` (the field's own collection). A bad value is `400 INVALID_QUERY`, `source.parameter` the parameter, `meta.field` the field, `meta.reason` and `meta.expectedPrefix` as above. A plain `UUID` field (R16) takes a bare UUID. `eq`, `neq` and `in` are the only operators a reference takes today and stay so; `ieq` on an id is `400` (case matters, R1). |
| R24 | **`include` and `fields`** take relationship and attribute names, never ids: unchanged. |
| R25 | **The display-field lookup of `GET /api/<collection>/{id}`** (spec p1/08 R6) runs only for a path id that is not shaped like a wire id (R1's regular expression). A display value that happens to have exactly that shape is reached by `filter[<displayField>][eq]`, not by the path. A wire-shaped id of the wrong prefix is R21's `404`, not a display lookup. |
| R26 | **A bare UUID is refused everywhere** a wire id is expected: path `404 … bareUuid`, body `400 INVALID_ID`, query `400 INVALID_QUERY`. There is no dual period (§5 Q2). |
| R27 | **Bulk and import.** A CSV, JSON or `.xlsx` bulk job (spec p6/09) takes ids in the wire form in its `id` column and every reference column, and writes the wire form in its results and error files. A bad id fails its row as `INVALID_ID` with `meta.row` and does not abort the other rows (as a unique violation does). Exports write wire ids. Spreadsheets compare case-insensitively in some functions: the bulk help text and `docs/` say never to lower-case an id (R35). |
| R28 | **Route-less ids in settings and config.** A config item refers to a collection, field, profile or flow by natural key (name), never by id (spec p2/20), so the config tree, bundles and `_define` carry no record id and change only by R7. Seed records in a bundle derive their UUIDv5 ids (spec p2/36 R17) and are served in wire form like any record. A setting value or a view definition that stores a record id (a saved filter, a pinned record in a view) stores the wire form; the saved value is validated as a query value is (R23). |

### Errors

| # | Rule |
|---|---|
| R29 | **One new code, `INVALID_ID`** (`400`, `kn-protocol/errors.yaml`), with `meta.reason` in `malformed`, `wrongIdPrefix`, `bareUuid`, `meta.expectedPrefix` (always, three letters) and `source.pointer` or `source.parameter`. It is the one stable code a client branches on. A path id answers the existing `404 NOT_FOUND` with the same `meta.reason` (R21). A client learns the expected prefix from its own request, never a record's existence. |
| R30 | **Cross-tenant and cross-node.** A well-formed wire id of another tenant, or outside the caller's reach (spec p9/03 R19), answers exactly as an unknown id does. The codec runs before any lookup, so a decode error never reveals a record. |
| R31 | **Log lines and audit entries** that print an id print the wire form (the audit store keeps the UUID column and serves the wire form, p10/19). Tracing attributes of the internal buses keep the UUID. |

### Surfaces: where the codec runs

The rule is one boundary: **a UUID becomes a wire id where a document, frame, message or file
leaves a service for a tenant's client, code or file, and a wire id becomes a UUID where one
enters.** Between kn services, in the database, in tokens and in assertions, ids are UUIDs.

| # | Surface | Where it is applied | Form after |
|---|---|---|---|
| R32 | **kn-core record API** (`core-api`, `core-query`, `core-metadata`) | output: `resource.rs`, `core-api/jsonapi.rs` (`version`, `link_to_many`, `receipt`), `core-query/include.rs` linkage, aggregates; input: `body.rs` (linkages, `data.id`), `core-query/get.rs` (path), `grammar.rs::typed` and the hierarchy operators (query) | wire |
| R33 | **Config and system resources** (`/api/collections`, `/api/profiles`, tokens, config plans, settings, `me`) | they are collections or register resources (R9, R11), so R14–R23 apply with their prefixes. `GET /api/me` serves `usr_…` and its `orgNode` and `orgAssignment` relationships wire ids (spec p9/02 R27). | wire |
| R34 | **kn-edge** | no id is parsed or formatted: routes match `{id}` as a path segment (kn-edge-core has no record-id handling; the implementer confirms by the R6 scan). Rate-limit keys, logs and admission use the claims' UUIDs. The edge's `INVALID_PATH` rules (p1/10) already admit `_` in a segment. | none |
| R35 | **Events** (`core-events`, the outbox envelope, `kn-protocol/schemas/events/*`, `asyncapi/realtime`): the public form a webhook, a module delivery, `events`-type queries and the realtime socket serve carries wire ids for `recordId`, `userId`, `tenantId`, the actor and target ids and the event's own `id`. NATS payloads between kn services stay UUID, and the one publisher that sends outward (webhook sender, module host, realtime hub) converts through the registry of the event's tenant. `subscriptionId` on the socket is client-chosen and stays opaque. The `format: uuid` of each public event schema becomes `$ref WireId` with the prefix named in `x-kn-id-prefix` (R41). | wire outward |
| R36 | **Realtime** (`core-realtime`) | frames carry record ids as wire ids; `watch` requests that name a record or a view's record-scoped parameter take wire ids (decoded by R23's rule); a socket's binding is still the token's. | wire |
| R37 | **Flows and record tools** (`core-flow-runs`, spec p3/03, p3/06): the run state `{input, trigger, run}` holds wire ids (`$.trigger.record.id`, `$.input.recordId`); the record tools (`get`, `create`, `update`, `delete`, `query`) take and return wire ids and refuse a bare UUID with `INVALID_ID`; a run's own id is `frn_…` and an approval's `apr_…`. Formula and validation-rule environments see wire ids for `id` and for reference fields (a formula's text result is served to users, so it matches what the API shows); the evaluator never sees a UUID of a record. A wire id is a string, so every existing formula that compares or concatenates ids keeps working with the new text. | wire |
| R38 | **Modules** (kn-sdk-rust `kn-module`, `kn-extension`, the module host and `/internal/modules/*`): everything a module's code reads or writes is wire; a module-originated id on an internal route (`/internal/modules/record-access`, record port calls) is decoded by the module host against the collection the call names. kn-sdk-rust exposes `kn_wire_id` so a module formats ids itself. | wire |
| R39 | **kn-mcp** calls core's API as the caller, so ids flow through unchanged. Its tool schemas change: `UUID_PATTERN` (`kn-mcp/src/automation.rs:79`) becomes `WIRE_ID_PATTERN` (R1's pattern) with the prefix named in the property description where the collection is fixed, and the `{"format": "uuid"}` at `automation.rs:606`, `operations.rs:1014` and the generated `kn-protocol/generated/agent-tools.json` follow. A tool call with a bare UUID answers core's `INVALID_ID`, returned to the model as a tool error with the expected prefix, which is enough for it to retry. |
| R40 | **kn-files and kn-identity** serve JSON:API resources (attachments, claim links, delegation, sessions): each resource `type` has a register prefix (R11) and their handlers use `kn-wire-id` at their own boundary; the OAuth/OIDC endpoints (`/oauth2/*`, `/userinfo`, JWKS, the device grant) are standards-shaped and keep UUIDs in claims and parameters (§5 Q1). `org_assignment` on the refresh grant stays a UUID: the shell takes it from the token it holds. | wire for JSON:API; UUID for OAuth |
| R41 | **Contracts.** Every `format: uuid` on a property of a public OpenAPI or JSON Schema file in `kn-protocol` is classified by the implementer: a resource id becomes `$ref: 'schemas/wire-id.v1.schema.json'` (the R1 pattern, with `x-kn-id-prefix` naming the prefix, or `x-kn-id-prefix: from-type` on a generic record route); a claim, an internal header or a stored-only value keeps `format: uuid` and gains `x-kn-internal-id: true`. `scripts/lint-ids.py` (new, in the protocol job) refuses a public `format: uuid` with neither mark and a path `{id}` parameter with no `pattern`. The generated Rust and TypeScript types follow (`pnpm generate`). |
| R42 | **SDKs and shell.** `@kn/sdk` gains `ids.ts`: `isWireId(s)`, `wireIdPrefix(s)`, `encodeWireId(prefix, uuid)`, `decodeWireId(s)` with R2's vectors, and a `WireId<P>` template type (`` `${P}_${string}` ``) used by the generated resource types where the prefix is fixed. The shell's two UUID checks (`kn-shell/src/auth/orgNode.ts`, which validates the token's node claim) stay, since that is a claim; every place the shell builds `filter[orgNode]` from the claim goes through `encodeWireId('org', claim)`. `kn-ui-core` (Rust, the web WASM and native apps) formats and parses ids with `kn-wire-id`; a render tree's ids are wire. A UI route's `:id` segment is a wire id. |

### Migration

| # | Rule |
|---|---|
| R43 | **One change, no dual period** (nothing is in production). A migration adds `collection.id_prefix` (`NOT NULL`, with a unique index on `(tenant_id, id_prefix)`) and fills it: system collections from their definitions (R9), user collections of existing databases by a one-off derivation inside the migration (the first three letters of the name, then the next free letter combination in alphabetical order), which exists only to carry dev and test databases across. No stored id changes. |
| R44 | **Every acceptance suite, fixture and SDK test that builds ids** is updated in the same PR: ids a test reads from a response work unchanged; ids hardcoded as UUIDs (fixtures, seeds, a path built by hand) become wire ids through a helper in `acceptance/lib` (`wire('usr', uuid)`). A repository scan (`scripts/lint-ids.py --tests`) lists remaining UUID literals in `acceptance/**` and fails on one not marked `claim` or `internal`. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Every id on every public surface changes form.** | yes | The job (§1). Nothing is in production (R43), so no client is mid-flight. |
| C2 | **New crate `kn-wire-id`**, new `kn-protocol/ids.yaml` and `schemas/wire-id.v1.schema.json`. | no | One codec and one register (R5, R11). |
| C3 | **New attribute `collections.idPrefix`**, a unique column and reserved system prefixes. | yes | R7–R10. |
| C4 | **New error code `INVALID_ID`** and `meta.reason` on the existing `404 NOT_FOUND`. | yes | R21, R22, R29. |
| C5 | **A bare UUID is refused** on every input. | yes | R26: no silent acceptance of a wrong form that would hide a client's bug. |
| C6 | **Formulas, validation rules, flows and module code see wire ids.** | yes (for a tenant's rule text) | R37, R38: the text a tenant's rule reads is the text its users see. |
| C7 | **The display-field lookup skips wire-shaped ids.** | yes (a corner) | R25: an id's shape is reserved so a display value cannot shadow an id. |
| C8 | **Tokens and OAuth keep UUIDs.** | no | §5 Q1: they are protocol and service-internal values. |

## 4. Not ported

Nothing. Today's Kelta has no typed ids. (The reference serves UUIDs; Kelta Next's wire form is new.)

## 5. Open questions

For Craig. Each has my recommendation.

1. **Do tokens' node and user claims become wire ids?** The gap note leans yes, for log
   consistency. Cost: `sub`, `org_node`, `org_assignment` and `tid` are parsed as UUIDs by kn-edge,
   kn-identity's grants, `kn_service::assertion` and every `NodeBinding::node` call site (spec p9/02
   R18, R26), and OIDC fixes `sub` as an opaque string a relying party echoes. *Recommend no*: keep
   claims, assertions and internal headers as UUIDs (R40). Logs stay consistent because a log line
   prints a wire id wherever a person reads it (R31), and the shell converts a claim once with
   `encodeWireId`. A later yes is a flag day across the security paths, so decide it separately.
2. **Accept bare UUIDs for a while?** *Recommend no* (R26): nothing is in production, a dual period
   hides a client still sending the old form, and every test is updated anyway (R44).
3. **A required prefix, or one assigned by the platform?** R7 makes it required and suggests one in
   the editor. *Recommend required*: a prefix is part of every stored external reference (a
   spreadsheet, an email, another system), so a person should choose it knowingly; an
   auto-assigned one would be a hardcoded naming scheme (rule 1).
4. **Uppercase prefixes or longer ones.** Craig's gap fixes three lowercase letters, so 17 576 per
   tenant. *Recommend as written*; a tenant with more than a few hundred collections is not
   expected, and a later 4-letter extension would change R1's width only.
5. **Case-insensitive media.** Base 62 mixes cases, so a case-insensitive lookup (a spreadsheet's
   `VLOOKUP` against a lower-cased export, a case-insensitive collation outside Kelta) can confuse
   two ids. Collisions are astronomically unlikely, but exact-match lookups can fail. *Recommend
   accepting it* and saying so in the bulk and export help text (R27); the alternative, base 36,
   needs 25 characters and loses R4's property in the usual ordering.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3 | `kn_wire_id::tests::vectors` (nil, the sample, max), `::round_trips_ten_thousand_random_uuids`, `::a_body_above_max_is_malformed`, `::prefix_shape` | kn-sdk-rust unit |
| R2 | `@kn/sdk ids.test.ts › the same vectors`; a cross-language check that both read `kn-protocol/ids.vectors.json` | TypeScript unit |
| R4 | `kn_wire_id::tests::string_order_is_uuid_order`; `wire-ids.spec.ts › sort=id and a string sort agree` | unit; black-box |
| R5, R6 | `scans::no_ad_hoc_id_parsing` (kn-core, kn-files, kn-identity, kn-mcp); the biome rule test in kn-shell | scan tests |
| R7, R8 | `wire-ids.spec.ts › idPrefix is required, immutable and unique`; `› a system prefix is refused`; `core_metadata::collections::tests::prefix_rules`; `collection-wizard.spec.ts › a taken ID prefix is reported at its input without resubmitting`; `wizard/steps.test.tsx` prefix suggestion, restored draft and definition body | black-box; unit |
| R9 | `core_model::kernel::tests::system_prefixes_are_unique_and_complete`; `kn_core::metadata_docs` (the generated `system-collections.md` lists each) | unit |
| R10 | `core_metadata::registry::tests::by_prefix_is_built_on_config_changed` | unit |
| R11, R12, R41 | `scripts/lint-ids.py` self-test; `ids_yaml_prefixes_are_unique_and_disjoint_from_collections` | protocol job |
| R14, R15, R17 | `wire-ids.spec.ts › a record, its relationships and its links serve wire ids`; `core_metadata::resource::tests::ids_are_wire` | black-box; unit |
| R15 | `wire-ids.spec.ts › a polymorphic reference takes its type's prefix`; `› a prefix that disagrees with the type is INVALID_ID` | black-box |
| R16 | `wire-ids.spec.ts › a UUID field keeps a bare uuid` | black-box |
| R18 | `record-history.spec.ts › versions serve wire ids from the version's own definition`; `core_metadata::history::tests::old_snapshot_reference_uses_version_definition` | black-box; unit |
| R19 | `wire-ids.spec.ts › search hits, aggregate groups and includes serve wire ids` | black-box |
| R21, R26, R30 | `wire-ids.spec.ts › a malformed, wrong-prefix or bare id is 404 with meta.reason`; `› another tenant's id is an unknown id` | black-box |
| R22 | `wire-ids.spec.ts › a body linkage with a wrong prefix is 400 INVALID_ID at its pointer` | black-box |
| R23 | `wire-ids.spec.ts › filter values and hierarchy operators decode ids`; `core_query::grammar::tests::reference_values_are_wire_ids`, `::ieq_on_an_id_is_refused` | black-box; unit |
| R25 | `core_query::get::tests::wire_shaped_ids_never_fall_through_to_the_display_field` | unit |
| R27 | `acceptance/automation › bulk-jobs.spec.ts › ids in a CSV are wire and a bad one fails its row` | black-box |
| R28 | `acceptance/config › a bundle seed record is served with a wire id`; `core_config::tests::no_record_id_in_the_tree` | black-box; unit |
| R31 | `kn_audit::tests::entries_serve_wire_ids`; the audit API case | unit; black-box |
| R32, R33 | covered by R14–R23; `wire-ids.spec.ts › /api/me serves wire ids` | black-box |
| R34 | `kn_edge_core` scan: no id parsing outside claims (part of R6) | scan |
| R35 | `acceptance/events › webhooks.spec.ts › a delivery carries wire ids`; `core_events::tests::internal_payload_stays_uuid_public_form_is_wire`; `core_realtime::protocol::tests::frames_carry_wire_ids` | black-box; unit |
| R37 | `flows.spec.ts › the run state and record tools use wire ids`; `core_flow_runs::state::tests::one_shape_per_trigger` (updated); `core_formula` env test `reference_values_are_wire` | black-box; unit |
| R38 | `core_modules::record_access::tests::module_ids_are_decoded_against_the_named_collection`; the module conformance suite (`kn-conformance`) case | unit; conformance |
| R39 | `kn_mcp::automation::tests::tool_schemas_use_the_wire_pattern`; `agent-tools.json` is regenerated and diffed | unit; protocol job |
| R40 | `kn-files` and `kn-identity` JSON:API cases in their suites; `kn_identity::oidc` tests unchanged (claims are UUIDs) | black-box |
| R42 | `@kn/sdk ids.test.ts`; `kn-shell orgNode.test.ts › the filter value is a wire id`; `kn_ui_core::ids::tests::vectors` | TypeScript, Rust unit |
| R43 | `kn_core::migrate::it::id_prefix_fills_and_is_unique` | kn-core DB test |
| R44 | `scripts/lint-ids.py --tests` in the acceptance job | script |
| C4 | `errors.yaml` entry for `INVALID_ID`; `kn-protocol` lint | protocol job |

Every rule and change above has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `ids.yaml` and `ids.vectors.json` (new); `schemas/wire-id.v1.schema.json` (new);
`errors.yaml` (`INVALID_ID`; `meta.reason` on `NOT_FOUND`); `collection-definition.v1`,
`collection-schema.v1` and `schemas/config/types/collections.v1` (`idPrefix`); every public
`format: uuid` per R41 (the OpenAPI files under `openapi/core`, `openapi/notify`, `module/openapi.yaml`;
`schemas/core`, `schemas/identity`, `schemas/notify`, `schemas/settings`, `schemas/ui`; the event
schemas under `schemas/events`; `asyncapi/realtime.v1.yaml`); `generated/agent-tools.json`;
the generated types (`pnpm generate`, `kn-sdk-web/packages/sdk/src/generated/core.ts`).
kn-sdk-rust: `kn-wire-id` (new), `kn-jsonapi` (link and identifier builders), `kn-audit`, `kn-module`.
kn-core: a migration for `collection.id_prefix`; the kernel and every
`metadata/system/collections/*.json` (`idPrefix`); the sites of R32–R38. kn-mcp, kn-files,
kn-identity (JSON:API handlers only), kn-sdk-web (`ids.ts`), kn-shell, kn-ui-core, kn-dev
(`acceptance/lib`, `scripts/lint-ids.py`).

## 8. Docs to update

`kn-core/docs/schema.md`, `system-collections.md` (generated, the prefix column), `events.md`,
`errors.md`, `query.md` (id filters), `flows.md`; `kn-core/CLAUDE.md` (the scan rule R6);
`kn-protocol/README.md` and `docs/` (the register, the id lint); `kn-sdk-rust` and `kn-sdk-web`
READMEs; `kn-mcp/CLAUDE.md`; `.claude/docs/acceptance.md` (the `wire` helper); the bulk-job help
text (R27); `inventory/features.yaml` (`core.api.wire-ids`, `core.protocol.id-register`);
`specs/p10/README.md` index; this status line. A **security PR** (R6's scan and the core-query paths),
so it waits for Craig's review.


### Follow-up after #1101

The `launchable-flows` projection serves the same `flw_` id as the underlying flow, as required
by p8/19 R14 and R16. Its self links and page cursors use that identity. The read endpoint also
accepts its earlier raw UUID and reserved `lfl_` forms. This lets an MCP `run_flow` call pass the
catalog id straight to the ordinary strict flow-run relationship API.

### Raw ids left in error `meta` and the config items API (2026-12-23)

`recordId` of `config-items` and the ids in error `meta` are wire ids (R14, R33): `existing`
(`DEFAULT_VIEW_EXISTS`), the generic `reference` refusal's `value` (and
`detail`), a quota's `orgNode`, `owner` and `parentId`, `dependants[].key` of the org tree, node settings, domains, email domains
and defined sets, `id` of a taken name, `child`, `offboarding`, `runId`, `activeRuns`, `pushId`, and
the domain and config rows of an offboarding's blockers. The test harness turned wire ids back into
UUIDs before a test read an answer, so no test saw a raw one; it now refuses a bare UUID in any
error `meta` first (`kn_core::testing::assert_wire_errors`). Not an id: `meta.group` of
`LEDGER_ALREADY_REVERSED` is the entries' `entryGroup`, a plain UUID value that names no record
(p10/04).

### Wire ids in the config audit, the settings API and the module routes (2026-12-23)

- **Config audit** (R14, R18, R23, R33). `recordId`, `actorId` and the ids in `links.history` are
  wire ids. An entry's id is `<configType>/<recordId>/<versionId>`, both wire ids. The filters are
  `filter[recordId][eq]` and `filter[actorId][eq]` (they were `recordUUID` and `actorUUID`); a record
  id's prefix names its config type, so the type filter is optional with it.
- **Settings** (R14, R21-R23). A value's id, its `profileId` and `orgNodeId` linkages, the
  `scopeId` of `source` and `chain`, and a conflict's `meta.id` are wire ids, on `/api/me`,
  `/api/admin` and the platform's tenant settings routes. The paths no longer take a UUID. A tier's
  `scopeId` stays its code, and the platform's stays `platform`. A bad linkage id stays
  `400 INVALID_PAYLOAD` at the relationship, as any other linkage the settings API refuses.
- **Modules** (R14, R21, R22). Module versions, in both stores, serve and take `mvr_` ids; installs
  and applies take `tmo_` and `tma_` ids alone; `meta.tenantModule`, also in the `dependants` of
  `MODULE_PORT_IN_USE`, is a wire id.
- **Operation plans.** A plan checks its parameters against the contract, so a plan of one of these
  operations takes the wire id and refuses a UUID when it is drafted.
- **Tests.** `assert_wire_errors` has no exemption but `requestId` and that ledger group. `settings/it.rs`,
  `setup_audit.rs` and `module_installs.rs` also read the raw bytes, and send a bare UUID to see it
  refused.

- **PAT audit targets** (R31). The public tenant `audit-events` resource serves a `pat_` target ID
  when `targetType` is `pat`, using the permanent register. Historical stored UUIDs and the audit
  digest inputs are preserved. The filter continues to match both stored and wire target IDs.

Still UUIDs, each its own contract: `module-tasks`, their heartbeats and `module-events` (typed
`Uuid` in the module SDK), a dead letter's `eventId` and a replay's `deliveryId` (the module reads
the same ids in the delivery), and the ids of the unstored `tenant-module-health-checks` and
`tenant-module-dead-letter-replays` (no route takes them). Internal contracts keep UUIDs (R40).

### Wire ids in the documents API (2026-12-29)

The documents routes (spec p6/12) were left out of the surfaces above, though `documents.yaml` already asked for wire ids.
Two register prefixes are new: `documents` `gdo` and `document-previews` `dpv` (R11). Not `doc`: the
setup editor suggests a collection's first three letters (R7), so a tenant's own collection is likely to hold it.

- **Output** (R14, R15). A document's `id`, links and `Location`, a page's `<document id>:<n>`, `record`,
  `generatedBy`, `flowRun`, the `snapshot` linkage, the list's `next` link, a form document's `document`
  linkage (spec p6/17), the output of `document.generate` (R37), a kept document in an erasure's
  `surfaces` and an offboarding's blockers, and the documents of an org export with their file names.
- **Input** (R21-R23, R26). A path id or `page[after]` that is no `gdo_` id is `404 NOT_FOUND`. A body's
  `record` is `400 INVALID_ID` at its pointer, for documents, previews and forms; the `expectedPrefix`
  is there once the collection is known, so a text of no wire form is refused without it.
  `filter[record]` is `400 INVALID_QUERY`. A form document's own ids no longer take a UUID either. A
  flow step's bad `record` is `Document.NotFound` (`Form.NotFound` for `form.start`).
- **Unchanged.** The audit rows of `document.*` and `form-document.*` keep the stored ids (R31).
- **Tests.** `authz_it::documents::documents_speak_wire_ids` reads the raw bytes;
  `acceptance/automation/tests/documents.spec.ts` compares `record` with the record's own id.

### Wire ids in the input of an event run (2026-12-29)

An event flow (spec p3/09) got the audit payload as `$.input` with stored UUIDs, which the record tools,
`document.generate` and `form.start` refuse (R37), so it could not act on the record that started it.

- **Where** (R35, R37). `core_flow_runs::events` converts the payload once, when it starts the runs: the
  run's stored `input` and the run state's `$.input` are the same wire form. The audit store, `KN_AUDIT`
  and `KELTA_EVENTS` keep the UUIDs, so digests, dedupe and replays do not change.
- **Which members: data, not a list in code** (rule 1). A UUID member of an event's payload schema or
  `detailsSchema` names its prefix: `x-kn-id-prefix` where it is fixed (`usr`), or the new
  `x-kn-id-prefix-from` where a sibling decides:
  - `{"member": "collection"}`: the sibling holds a collection's name (`details.record`);
  - `{"member": "type", "prefixes": {"user": "usr", ...}}`: the sibling picks one (`target.id`).
- **The input schema.** `scripts/event-input-schema.mjs` carries the annotations into the entry's
  `inputSchema` and turns each annotated `format: uuid` into R1's pattern. `validate.mjs` refuses a
  triggerable entry whose input still has a `format: uuid`, so a new entry cannot forget one. A launch
  is checked against this schema (spec p3/09 C9), so a run's input is still a valid launch input.
- **A collection's prefix** is read from its row in the run's own transaction, not from the registry: a
  process whose registry lags would otherwise hand the flow a UUID, silently.
- **What stays as it is.** Text that is no UUID (a client id, a wire id a module published); an id whose
  collection is gone; a `target` of type `grant`, whose id may be a device session's or a connected
  app's grant, and of type `record`, which no triggerable entry has.
- **`$.trigger.eventId`** of an event run is an `evt_` id, as a record run's already was. The run's
  `triggerEvent` attribute stays the stored UUID: it is the redelivery key (spec p3/09 D12).
- **Tests.** `core_flow_runs::wire_input::tests`;
  `kn_core::authz_it::event_triggers::an_event_run_acts_on_the_record_that_started_it` reads the stored
  values; `event-triggers.spec.ts › an event starts an active flow once with its payload as input`.
