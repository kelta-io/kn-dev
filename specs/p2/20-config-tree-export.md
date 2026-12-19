# P2.20 — Config tree and export

> **Status:** 🟡 Built in kn-protocol, kn-core and kn-dev, with the Windows publication adapter still explicit `unsupported`; product Q1/Q2 approved 2026-11-03; independent SPEC security review closed at `d7e84fdfc1872b62fbca775ae8c382919395a6a6`. Deployed and gate evidence pending (§6 → Build evidence).
> **Repos:** kn-core, kn-protocol, kn-dev · **Extractor:** edge_identity_knobs, 2026-11-03, distinct from the future implementer.
> **Implementer:** p2/20 implementer session, 2026-11-06, distinct from the extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`; historical `kn-acceptance` at `222d884`.

## 1. Scope

Inventory: the export part of `core.tenancy.packages` (reviewed change), plus Phase2 row20.
Define one versioned canonical tenant tree, full/selected export API, and `kn config export`.
Preserve the reference jobs of whole-tenant export, selected items, collection-focused related
configuration, excluding types, downloadable local output and tenant/permission protection.
Use08's generated schemas/item forms/graph/provenance, never an export type enum or copied DTO.

This slice does not plan/apply/import (31), add bundles/seed records/packages page (36), Git
promotion (37), user data/history30, or instantiate future vault/config/module engines. The
export → apply → export byte-identical roundtrip remains31;20 proves repeat exports and CLI/API
bytes today. Later type registration automatically joins the same mechanism.

### Existing Next contracts and actual gaps

08 already specifies inTree, item forms, natural-key references, canonical pretty bytes and
x-kn-env including schema-from. Its API is paginated natural-key config-items, not a coherent
export snapshot. Current config::load takes a supplied transaction; existing config API
snapshot uses writable READ COMMITTED and VIEW_SETUP/platform-exposure filtering, not proof of
full14 collection/field projection. Export must reuse/strengthen current admission; composing
many independently paged HTTP reads cannot guarantee a coherent complete tenant tree.

No current API/CLI exports a file set, no sidecar metadata or tree loader exists, and kn's
current clap tree has no config command. Vault credentials type is Phase3 per protocol config
README: preserve declared name references now; do not fabricate a credential inventory reader.
08 schema/reference annotations must be interpreted using the authoritative storage codec;
a raw nested UUID diagnostic fallback is not a portable natural-key export.

## 2. Behavior to keep

| # | Rule | Reference / Next authority |
|---|---|---|
| R1 | Default export selects every inTree item of every registered CONFIG/TENANT type; never users/data/history/logs/per-user items, unedited package rows, platform-owned generated rows, or `protected`, platform-exposure and `local` setting values (spec p2/31 C14; spec p3/15 C2). Modified package rows remain exportable. Empty export is valid and explicit. | PackageService.resolveExportOptions:101–136; approved08 Tree membership / Phase2Q2. |
| R2 | Explicit roots use `(type,natural key)`; present empty roots means none, not all. Graph closure can select dependencies, dependants or both generically; excludes are applied explicitly and recorded. Unknown roots/types are errors, not silently ignored. | PackageService:108–185, tests collectionNames/explicit-empty/exclude;08 graph. |
| R3 | Whole and selected exports preserve every eligible type's authored values, natural-key references, composite keys, array order and nested null versus omission. No database UUID transport, audit/derived/server-only values, secret payload or implicit name guessing. | PackageServiceExportTest natural-key/jsonb/global-picklist regressions;08F1–F8. |
| R4 | Files are deterministic UTF8:08 canonical pretty JSON, LF and one final newline; unchanged logical state/options yields identical paths/bytes/digest, independent of SQL order, replica or topology. No exportedAt, tenantUUID, instanceUUID or random IDs affect the tree. | Reference exports portable config;08 canonical-vectors and Phase2 row20. |
| R5 | One JSON item file per selected item under its type, addressed reversibly by natural key with no traversal/case-fold/Unicode-normalization collision. Long annotated text is a sidecar preserving exact authored bytes; hydrate before08 schema validation. | Phase2 one-format decision; docs/authoring/packages.md portable authoring job. |
| R6 | Every x-kn-env subtree, including attached schema-from/nested values, is removed from base content and placed in the named overlay; hydrate restores exact presence/null/arrays. No unmarked value is moved because its field happens to look like a URL. |08 Tree membership x-kn-env; Phase2Q2. |
| R7 | Credentials are declared/referenced by natural name only. The export never reads/decrypts/copies a vault secret, credential hash, token or notification intent. Missing portable reference resolution fails rather than falling back to UUID. | Phase2Q2; protocol config README Secret references; rule5. |
| R8 | Export requires current authenticated nonportal VIEW_SETUP and CUSTOMIZE_APPLICATION, plus current underlying READ/exposure/field authority for every selected item and required metadata. Fail whole export if complete selected content cannot be disclosed; never call a partial masked tree complete. Foreign tenant/body override cannot widen access. One platform actor is admitted: the drift job's writer `jobs.core.config-git.drift` sees every in-tree item and stores only counts (spec p3/15 C10); any other platform export is refused. A queued git push is admitted again at each attempt as its requester, and a request made by a PAT stops being admitted when that PAT is revoked or expires (spec p3/15 C4). | PackageController.requirePermission CUSTOMIZE_APPLICATION;14,19 historical review;08 access. |
| R9 | Content, graph, provenance, schema-from and metadata needed for one export use one coherent tenant read snapshot/current authorization admission. Concurrent committed edits produce old-or-new coherent output or an explicit retryable failure; no mixed references/schema/provenance. | Snapshot portability job;08 schema/graph and current14. |
| R10 | Export reads configuration without config writes, plan/history rows, outbox events or cache mutation. Current data remains unchanged on success/failure. Partial export scope/external dependencies are explicit. | Reference export job; deliberate change C3 replaces best-effort history. |
| R11 | API returns a bounded standard JSON:API resource containing exact file texts, manifest and checksums; errors are JSON:API and no successful partial files. CLI consumes it as an API client with OIDC/PAT, needs no DB/NATS/bootstrap secrets, verifies all bytes then writes atomically. | Reference CLI metadata.runExport; Next rules2/9 and approved01. |
| R12 | CLI defaults to a new destination directory, refuses existing destinations/symlinks/path escapes, and never leaves a successful-looking partial tree. Network/auth/hash/schema/path/I/O errors give nonzero with bounded redacted diagnostics. No PAT in args, logs or tree. | CLI downloadable config job; Next standards/secrets/timeouts. |

### Proposed version1 tree (technical review required)

`config-tree.json` is the canonical manifest, with `formatVersion:1`, selected root/closure/
exclude options, type→schemaId/schemaHash map, sorted items `{type,key,file}`, sorted external
requirements `{type,key}` and sorted data-file `files` records `{path,bytes,sha256}`. It excludes its
own hash to avoid self-reference. No timestamps or source tenant/instance identity. Source
provenance labels may be included only if stable and necessary to reconstruct package/tenant
semantics; do not bake database identity into portable bytes. Missing/deferred dependencies
are explicit requirements, not silently copied unedited package rows. External requirements
must pass the same current metadata disclosure rules.

Item paths: `<type>/k~<readable-key>.json` for a payload of at most180 ASCII bytes.
ASCII letters, digits, underscore, hyphen and dot stay literal; other UTF8 bytes use uppercase
`%HH`, without Unicode normalization. For keys containing uppercase ASCII letters, append `~`
and a lowercase hexadecimal bitmap without leading zeroes. Bit0 represents the first ASCII
letter, bit1 the second, and so on; punctuation and non-ASCII bytes have no bit. This preserves
readable case while distinguishing case-only keys even on case-insensitive filesystems.
For example `ARRAY` becomes `k~ARRAY~1f.json` and `acceptedAt` becomes
`k~acceptedAt~100.json`.

If the readable payload exceeds180 bytes, use the original encoding (only lowercase ASCII,
digits, underscore and hyphen literal, all other UTF8 bytes uppercase `%HH`). Greedily group
whole one-character or three-character tokens into maximal chunks of≤180 ASCII bytes.
One chunk uses `<type>/k~<chunk>.json`. Multiple chunks use
`<type>/k~<chunk1>/k~<chunk2>/.../k~<chunkN>/item.json`: every directory chunk has the prefix,
so a later chunk equal to `con`, `aux` or `lpt1` is never a Windows device alias. Readers also
accept original encoded paths for existing exports and checkouts. Decode exactly once and
verify the path is a canonical readable or original spelling for the resulting key. Reject
malformed UTF8, split escapes and duplicate logical items. No hashed item key substitutes.
Type directory names must pass the format's portable reserved-name validation. Overlay leaf uses `environments/e~<encoded-label>.json` for the same alias
reason. Proposed format bounds:≤8192 path bytes and64 key chunks; an unrepresentable selection
fails as a whole before output, not truncation/hash substitution. Independent review must prove
all currently registered natural-key domains fit these bounds and define the error for future
types that do not. CLI preflights its supported filesystem limits, relative paths, unique and
case-fold-unique names, symlinks and traversal before publishing a destination. Protocol vectors
must include multibyte Unicode, escape/chunk boundaries and device-name payloads in later chunks.

Recommend declarative `sidecar:{extension}` on authoritative string field/subschema metadata,
published as `x-kn-sidecar:{extension}`. Extension is bounded lowercasealphanumeric and seeded
by the owning type, not a per-type exporter switch. Always externalize such a value (no unstable
length threshold), including empty string. JSON carries exact closed `{"$knFile":"relative/path"}`
placeholder at that **declared string** location; sidecar raw UTF8 preserves CRLF/trailing newline
exactly. Placeholder is a file representation, not an08 item value; only hydrate then validate.
Use the same declared annotation through schema-from. Reject collision/unexpected placeholder/
missing or unlisted sidecars. Annotate actual readers' authored template/formula/Cedar content
in their producer definitions; do not label every long string or invent future types.

`environments/e~<encoded-label>.json` is a closed `{"entries":[...]}` object of sorted
`{type,key,pointer,value}` entries with RFC6901 pointers. Default label `default`; explicit
name is operator input, not inferred tenant identity. Select only outermost matching x-kn-env
subtrees. Replace each original subtree with the exact closed **file-form placeholder**
`{"$knEnv":"<that exact pointer>"}` in base, for object properties, array elements and the root
(pointer emptystring) alike. The original value is absent from base; its structural position
remains, so arrays never shift and object presence is never guessed. A null original value is
stored as null in the overlay, not confused with an absent slot. No unmarked sibling is moved.

Example: logical `{"values":["stable","private-origin",null]}` with only index1 annotated
becomes `{"values":["stable",{"$knEnv":"/values/1"},null]}` plus the one overlay entry at
`/values/1`. This does not move the stable sibling or erase the unannotated null. Multiple
marked indices retain their original indices. An annotation on the whole values array selects
that outer array once; no conflicting descendant entries are created.

Hydration validates the closed file representation/manifest first; requires a one-to-one match
between declared env placeholders and overlay entries for each selected item; replaces only
those exact existing positions once; resolves declared sidecars (including within overlay
payloads); then validates the logical08 item schema and natural key. It never appends/inserts
array elements, materializes absent arbitrary object paths, applies duplicate pointers or
recursively treats an authored marker-shaped object outside a declared annotation as a marker.
An authored marker-shaped JSON value inside an env subtree is stored as ordinary overlay data
and restored once, not interpreted recursively. Environment extraction precedes sidecar
externalization. Rehydrated files equal the original08 content exactly, including empty
containers, array order, nested null and property presence.08's original top-level null-elision
is retained; no raw-database null/absence distinction is invented.

Proposed canonical digest, independently reviewed as an unambiguous framing primitive:
SHA256 over exact ASCII domain `kn-config-tree\0v1\0`, then an unsigned64-bit big-endian file
count, then each file sorted by unsigned UTF8 path bytes. Each entry is unsigned64-bit
big-endian path-byte length, exact path bytes, unsigned64-bit big-endian content-byte length,
then exact content bytes. Hash raw bytes, not hex/hash strings. Every emitted file including
the manifest appears exactly once; no self digest inside manifest. Reject duplicate paths,
length/count mismatch or checked-arithmetic overflow before hashing. No locale collation,
Unicode normalization, newline conversion or second percent decode. API resource id is the
lowercase hex digest. JSON:API wrapper ordering/headers never enter the frame. A semantic
empty export still includes its manifest: the zero-file primitive vector is not a valid empty
export. Protocol must publish the exact framing/vectors before code; draft data-only vectors
in `fixtures/20-export-codec-vectors.json` are not passing runtime evidence.

### Proposed API and CLI

`POST /api/admin/config/exports` receives JSON:API `data.type:config-exports`, no client id;
attributes `{environment?:string, roots?:[{type,key}], closure?:exact|dependencies|dependants|dependants-with-dependencies,
excludeTypes?:string[]}`. Omitted roots=whole tree; roots[] = intentional empty; explicit roots
defaultclosure exact; an existing but non-inTree explicit root fails with a reviewed
ROOT_NOT_EXPORTABLE client error rather than ignoring it or exporting personal/package content; whole tree rejects nonsensical closure overrides. A collection-focused
job uses a collection natural-key root with `dependants-with-dependencies`: first take reverse
transitive closure from explicit roots; freeze that set; then add its forward dependency
closure. **Never restart reverse traversal from added dependencies.** Traverse selected inTree
nodes; non-tree dependencies become explicit authorized external requirements and are not
reverse-traversal bridges. Exact/dependencies/dependants modes mean only their named directed
phase. Excludes are applied explicitly; removed dependencies remain requirements. This preserves
collection-related jobs with generic schema edges rather than Java type-specific lists.

Concrete source-grounded witness from08's published fields schema: A.title→collections/A and
A.title→field-types/STRING; B.title→collections/B and B.title→field-types/STRING. An undirected
`both` traversal from A reaches the shared STRING node, B.title and unrelated B. The same fanout
can occur through a tenant-authored shared global picklist. Two-phase closure first gets A's
own fields, then their STRING/picklist dependencies; it does not add B by reversing from those
new dependencies. Existing08 graph tests and generated x-kn-ref declarations establish these
edge meanings; this is a source-grounded graph witness, **not a newly run live graph capture**.
The revised real API case creates A/B sharing STRING **and an actual tenant-authored global
picklist**, requires the shared inTree picklist is included and B stays absent; this tests the
two-phase rule beyond simply refusing traversal through unedited catalog nodes. Root must
review this result before any product question about the partial-selection UX.

Success200 `config-exports` resource id digest, attributes `{formatVersion:1,digest,files:[{path,
content,bytes,sha256}]}`. File records sorted by path; content UTF8 text, including raw sidecars;
manifest is one of those files. No binary/download exception under `/api`, no durable export
job/blob table, no broad public archive endpoint. `Cache-Control:private,no-store`. Per-file
hashes and limits are computed before reporting success. A future UI can download the same
file set; tar.gz bundles belong36, not this API's compatibility reason.

Errors follow existing catalog:401/403 before item disclosure;404 NOT_FOUND authorized missing
root;400 INVALID_PAYLOAD for unknown types/options/duplicate roots/invalid label;409 TYPE_CONFLICT
for wrong resource type,403 CLIENT_ID_UNSUPPORTED;503 on unusable current snapshot/dependency.
Add specific reviewed export errors for unresolved portable references, nonrepresentable path,
response limit and incomplete visibility. No error includes forbidden value/reference label.
New runtime response limits (items/files/UTF8bytes) need typed platform definitions and exact
bounds/recovery behavior as pinned by the technical annex before implementation acceptance; no silent pagination/truncation or empty success.

`kn config export --base-url <edge/tenant> --output <new-directory> [--environment NAME]
[--root TYPE:KEY ...] [--closure MODE] [--exclude-type TYPE ...]`. Root delimiter must preserve
composite-key colons (split firstcolon, percent/no additional decoding); optional roots absent
versus explicit empty selection needs a documented `--empty` flag. `KN_API_TOKEN` environment
or secure token-file option, never a token CLI argument. Whole default, labeldefault, path
relative to CWD. No server bootstrap config required. Finite HTTP deadline/response-byte cap,
verify complete file set/digest, stage in sibling private directory, fsync as supported, then
no-overwrite atomic publish. Failure removes owned staging only and preserves existing files;
no merging/deleting an existing checkout (37 owns managed-checkout workflow). Concurrent
destination creation/symlink substitution must be handled atomically, not check-then-rename.
Exit0 success,2 usage,1 API/network/validation/write failure; output only destination/digest/
counts, never token or config content. Secret-free config can still be confidential.

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Registry-derived one-item tree and graph selectors replace single format2 package/Java type-ID lists. | yes |08/Phase2 one format, stable names, automatic type registration. |
| C2 | Deterministic files/digest replace exportedAt/source UUID/name/version wrapping. Bundle name/version belongs36. | yes | Comparable environment/checkouts and reproducible bytes. |
| C3 | Read-only export has no best-effort export-history INSERT; mutation/apply history belongs31 and security audit11 may observe request without content. | yes | No false success/history atomicity claim or nondeterministic write side effect. |
| C4 | Complete current-authority snapshot or explicit refusal replaces loose multi-query/hardcoded export; secrets/users excluded by schema/tree policy. | yes | Tenant isolation and no partial tree mistaken for deployable desired state. |
| C5 | JSON:API exact text file set and no-overwrite CLI directory replace raw application/json attachment and overwrite-current-file behavior. | yes | Next standards; portable sidecars/overlays; accidental local loss prevention. |
| C6 | Profiles/declared authorization config participate by08 inTree, instead of reference blanket omission of legacyauthz. | yes | Current reviewed Q2 exports every config type, not obsolete V47 tables. |

## 4. Not ported

| What | Why / evidence |
|---|---|
| Preview/import/conflict modes/seedrecords/package install UI/history |31/36 own these jobs; reference PackageImportService and packages page not lost. |
| Sandbox-specific subset omitting reports/approvals |Phase6 owns sandbox; whole export must not silently drop valid config (PackageService.exportAllOptions:66–92). |
| Java enums/snake-case joined *_name DTOs/platform_instance source identity |Generated08 item forms/naturalkeys replace the representation; source UUIDs aren't portable tree content. |
| Best-effort package_history/exportedAt |C2/C3; extraction records it as change, not absent reference behavior. |
| Future vault decrypt/list reader, module layouts/flows not built yet |Generic annotations retain their jobs when registered; Phase3/appropriate slice owns actual engine. |

## 5. Open questions and technical blockers

The [independent technical review contract](20-technical-review-contract.md) records the original
source gaps. The [snapshot/format/publication annex](20-snapshot-format-contract.md) now pins
concrete resolutions, proposed bounded RO-RR preparation and all-writer order, annotation plan,
resource/error contracts and X01–X12 proof map. Independent Next-only SPEC security review
closed at `d7e84fdfc1872b62fbca775ae8c382919395a6a6` on2026-11-03 with no remaining
design-level security blocker. This is not runtime/implementation approval evidence.

Craig approved BOTH recommendations on2026-11-03:

| Choice | Approved resolution |
|---|---|
| Q1 | Require current authenticated nonportal VIEW_SETUP + CUSTOMIZE_APPLICATION and current underlying READ/exposure/field authority; fail the whole export when complete selected content cannot be disclosed. No separately delegated export permission. |
| Q2 | Preserve whole export plus selected/collection-focused exports using explicit two-phase directed graph closure, including the shared-STRING witness; no undirected fanout from shared dependencies. |

Approved Q2 tree membership/canonical JSON/environment overlay/secrets exclusion are settled,
not to reask. Bundle names/versions/apply authorization are out of scope.

Technical review now has a concrete packet: the annex resolves the RR-before-fence hazard
with utility relation locks before ANY query, a distinct SDK capability, fixed privileged
program and fresh post-narrow current-subject/field projection; it fixes8192 path bounds with
an actual generated-schema domain oracle, bounded sidecar names/annotation plans and limits.
The all-writer order received the exact-head SPEC review above. The NEW safe Windows
capability extension, protocol publication and X01–X12 runtime proofs remain explicit
engineering prerequisites, not permission to cut those OS jobs or adopt unsafe fallbacks.
Nested UUID fallback remains prohibited; compiled schemas must match same-snapshot package hashes. Profile setting scope
and credentials type do not exist just because the format admits them: tests for future types
must be implemented by those slices, with20 generic conformance tests automatically expanding.
Draft data-only codec vectors are in `fixtures/20-export-codec-vectors.json`: later-chunk
device names, escape-boundary splits, Unicode, array-index/null/root env positions, overlapping
annotations and literal marker-shaped JSON. They are specification data, not a fake codec or
a passing runtime model. A later implementer must run them through the actual shared codec.

SPEC review closure and product approval do not establish implemented support; these runtime
and dependency prerequisites still require production proof. This extractor must never implement20Rust after reading Java.

## 6. Test map

Seventeen draft cases in `acceptance/metadata-contract/tests/export.spec.ts` and
`export-cli.spec.ts` cover whole exports versus08
inTree, repeat exact file bytes/digest, selected empty root, selected collection closure,
protected denied/anonymous access, malformed options and file hashes/canonicalJSON. These run
against real Next API; they are not a fake server/filesystem export implementation.

| Rules/changes | Required test | Where/status |
|---|---|---|
| R1,R3,C1,C6 | all registered inTree items exactly match manifest; hydrate and compare08 content; user/record/audit/generated rows absent | metadata-contract/export.spec.ts initial cases + implementer hydrate extension |
| R2,C1 | explicitempty, roots/closure/exclude, missing roots/unknown types, cycles/externalrequirements | initial API cases + core export unit graph fixtures |
| R4,C2 | repeat bytes/digest both topologies; canonical numeric/Unicode vectors; independent SQLorder | API initial cases; core canonical/export vectors |
| R5 | filename escape/chunk/casefold/Unicode, exactCRLF empty sidecars, hydrate equality, duplicate/escape rejection | core::export_tree::portable_paths_and_sidecars (required, unimplemented) |
| R6 | nested/root/schema-from env, overlapping annotations, arrays/null/absence, label changes preserve base item files/logical values; overlay/manifest/digest change | core::export_tree::overlay_roundtrip (required); API real CORS setting overlay fixture after schema producer |
| R7,R8,C4 | no credentials/users/secrets, foreign/scoped/current denied failswhole, hidden references, currentauthloss | API initial anonymous/member; core exactauth/codec fixtures; futurevault conformance |
| R9 | paused export versus concurrent item/schema/provenance/reference edits yields coherentold/new or503 | core realPostgreSQL production export barrier test (required) |
| R10,C3 | SQL/outbox/history counts unchanged on successful/refusedexport | core realPG integration; API no fabricatedhistory assertions |
| R11,R12,C5 | installedcandidate kn CLI exports same API bytes, noDB/NATSenv, tokenredaction, exitcodes/timeout/partialfail, existingdest/symlink/concurrentdestination unchanged | acceptance CLI draft + kn CLI unit fakeHTTP boundary only for local failure injection |

Extraction validation: Node24 strict metadata-contract typecheck PASS;17 draft cases discovered
with no load errors; gate-list validation PASS; inventory mappings regenerated without changing
reference status. Native gate-tooling run:97 PASS,28 failures due host Bash3 lacking mapfile;
this is NOT a full tooling pass. Linux CI remains required. No API/CLI/browser/SMTP/live tree
was run.

### Build evidence

Merged: [kn-protocol #94](https://github.com/kelta-io/kn-protocol/pull/94) and
[#95](https://github.com/kelta-io/kn-protocol/pull/95), [kn-core #114](https://github.com/kelta-io/kn-core/pull/114)
(`426b6b5`). `kn` builds on Core `8c08bed`, the first commit every service pins that includes #114.

Ran on Linux, 2026-11-06, against real PostgreSQL through kn-core's test harness. The acceptance
cases ran once against a local `kn serve` debug build with Core's export branch patched in, not
a compose stack and not the final pins: 16 of 17 passed, and `ordinary member cannot export` did
not run for want of a `MEMBER_TOKEN` fixture. Nothing here is deployed or gate evidence.

| Rules | Test |
|---|---|
| R1, R3, C1, C6, C14 (p2/31) | `authz_it::config_export::whole_export_is_complete_repeatable_and_writes_nothing`, `::platform_managed_values_leave_the_tree` |
| R2, C1 | `::selection_refuses_rather_than_widens`; `core-metadata::export::tests` (closures, cycles, excludes, roots) |
| R4, C2 | `core-config-tree`: `determinism_and_the_empty_tree`, `file_set_digest_follows_the_published_frames` |
| R5 | `core-config-tree`: `portable_paths_and_sidecars`, `published_paths`, `later_chunks_keep_their_prefix_and_escapes_stay_whole`, `no_collisions`, `noncanonical_spellings_are_refused` |
| R6 | `core-config-tree`: `overlay_roundtrip`, `a_label_change_preserves_base_items_and_logical_values`, `a_sidecar_inside_an_environment_subtree` |
| R7, R8, C4 | `::only_a_current_administrator_exports`; `core-authz::config_export::tests::every_field_must_be_visible` |
| R9 | `::an_export_waits_for_a_protected_writer_and_sees_its_commit`, `::config_writes_wait_for_an_export`, `::grants_guard_an_existing_tenant_before_metadata`, `::the_catalog_guard_is_exclusive_with_a_platform_writer`, `::a_pool_of_one_exports`, `settings::it::a_platform_value_waits_for_an_export` |
| R10, C3 | `::whole_export_is_complete_repeatable_and_writes_nothing` (outbox and audit marks unchanged) |
| Limits | `::a_limit_refuses_and_names_itself`, `::a_mixed_package_refuses`, `core-config-tree::limits_refuse_the_whole_tree` |
| R11, R12, C5 | `kn/tests/config_export.rs` (the binary through the edge, no service environment); `kn::config_export` unit tests (argument parsing, answer verification, Unix publication) |

Not run or not built: the cases on a compose stack; both topologies; native macOS and Windows publication proofs. Windows exclusive publication has no safe
handle-relative primitive, so the CLI refuses there with an explicit `unsupported`: this stays a
blocker for the Windows job, not an adopted fallback.

Two calls the spec left open. A read-only field counts as visible for R7. `export.max-items` bounds
every config row the export reads, not only the rows it selects; the default of 10000 has not been
measured against a full tenant.

Slice31 adds export/apply/export against fresh tenant.36 adds bundles/UI,37 Git checkout.
Neither is claimed passing by20. Final20 needs realcandidate CLI+API in split/allinone, zero
selected skips, actual permissions/negative cases, twice-fresh cumulativegate39 evidence.

## 7. Contracts touched

Protocol-first, not runtime changes in this draft: config-tree manifest/file-set/request schemas
and OpenAPI core config export operation; config schema vocabulary x-kn-sidecar and owning field
metadata; portable path/overlay/sidecar/digest canonical vectors. Existing08 generated item
schema remains the hydrated logical shape, existing record writes/JSON:API identities unchanged.
kn CLI adds API-client command separate from serve/migrate bootstrap config. No new event or
mutating export/history table. New export limits/error catalog require review, not guessed code.

## 8. Docs to update

Protocol config README/format vectors, Core config/auth/operator guides, kn command/help and
acceptance/metadata-contract README; this spec's actual extraction/build/evidence status.
Owning future types add schema-sidecar/env annotations and their conformance fixtures. Inventory
export mapping only after observed results; do not mark entire core.tenancy.packages complete
because20export exists. Root owns central Phase2 status. No tags/releases or runtime implementation.

Independent-review follow-up: captured seven concrete blocker areas in20-technical-review-contract.md,
added exact domain/BE-u64 digest framing and data-only Unicode/empty/CRLF/annotation vectors,
and made the real-API draft independently recompute the aggregate digest. Updated strict
Node24 typecheck and15-case discovery passed at the prior checkpoint; all47 existing eligible metadata case identities
match the frozen milestone exactly. Gate-list validation and21 milestone/slice tooling checks
pass. Four framing-only vectors agree between independent Python and Node calculations;
this verifies specification bytes, not a runtime codec/export. Remaining review blockers,
protocol, product choices and real API/CLI/race execution remain open.


2026-11-03 technical follow-through: source audit uses SDK0cbcce1/Core4970ac4/Protocol4444358.
The conservative key-domain checker ran against all14 actual generated Protocol schemas;
maximum encoded key5466 bytes/full path5594 bytes (profile-field-permissions), within8192/64
chunks without relying on narrower ASCII write validators. This is bounded-domain arithmetic,
not an exporter/path codec or OS pass. Original digest framing fixtures are unchanged.
Two new draft black-box cases cover a maximum Unicode profile key and two actual candidate
CLI contenders publishing one destination; no existing case identity was renamed. Detailed
validation for this head is recorded in the PR; no deployed API/CLI/race proof is implied.
