# P2/20 — Proposed snapshot, file representation and publication contract

> Extractor/design proposal, 2026-11-03. Independent SPEC security review closed at
> `d7e84fdfc1872b62fbca775ae8c382919395a6a6` on2026-11-03. Product Q1/Q2
> approved by Craig on2026-11-03; approved Phase2 tree membership, canonical JSON, overlays and secret exclusion
> are unchanged. The SDK capability, export runtime and Unix filesystem adapter are built (main
> spec §6 → Build evidence); the Windows adapter and deployed proof are not. The
> reference-reading extractor MUST NOT implement Rust20.

Read with [the main spec](20-config-tree-export.md) and [the independent findings](20-technical-review-contract.md).
The latter records original findings; this annex supplies reviewable resolutions, not a claim
that writing a resolution makes its implementation proof pass.

## 1. Audited sources and distinct transaction requirement

Next sources: SDK `0cbcce171056d22e8191ca1e7db140fbf94fe2b6`, Core
`4970ac4bbabed6e16631aac14dc1ed0b91921486`, Protocol
`4444358ffc87a5870a054347e3f8edea445eb8a8`.

- SDK `kn-db/src/tx.rs::begin_tenant_read` begins RO repeatable read but immediately executes
  SELECT set_config for binding/timeouts. That can establish its snapshot before any fence.
  SDK `security.rs` implements17's writable RC preparation; it is not a20 RO-RR primitive.
  Proposed29 RO-RC/RW-RC preparations likewise do not supply this snapshot contract.
- Core `core-authz/src/config_api.rs::snapshot` uses begin_tenant, loads a snapshot, commits,
  then filters platform-exposure rows with a live settings registry. `TypesCell` freezes a
  process registry; it is not an authoritative deployment/catalog agreement proof.
- `core-metadata/src/config.rs::load` and its type reader use fetch_all, and `PlatformRows`
  permits external row lookup. `DefinitionRows` reads the settings registry. These interfaces
  cannot be reused unchanged for bounded same-snapshot platform schema-from resolution.
- Core `core-authz/src/access.rs::load` separately reads FIELD_GRANTS.14's compiler head alone
  does not certify fresh field authority; export requires the actual same-snapshot field
  projection, and24 remains the owner of any new field-security semantics.
- Core `core-model/src/spec.rs::FieldSpec` owns environment/mediaType/schemaFrom, not sidecar.
  `core-metadata/src/natural_key.rs` recursively substitutes target keys and joins parts;
  keys are opaque complete strings and must never be split to reconstruct composite parts.

PostgreSQL RR freezes at the first query. A SELECT advisory lock can freeze BEFORE it waits
for a writer: merely reading after that lock is not fresh. PostgreSQL documents the distinct
[LOCK TABLE before any SELECT](https://www.postgresql.org/docs/15/sql-lock.html) ordering.
Session-lock preparation before BEGIN is rejected: [PgBouncer transaction pooling](https://www.pgbouncer.org/features.html)
does not support session advisory locks. No session lock/reset assumption is introduced.

## 2. Proposed purpose-scoped RO-RR owner

New bootstrap-only noncloneable `ExportSnapshotAuthority::begin(target, actor, deadline)` owns
one pool checkout, one physical transaction and one TxId. The target TenantScope and verified
actor are immutable. It returns only a Core-private `ExportPreparingRead`; no ordinary module,
hook or caller receives PlatformTx, an arbitrary executor, a SQL callback or a role switch.
No public constructor from Db/TenantTx, target rebinding, RW conversion, DDL or commit-before-
completed-narrow operation exists. Separate types from17/29 retain explicit isolation modes.

### Snapshot establishment, not a post-hoc freshness guess

The proposed migrate-owned guard relations contain no business rows:
`public.kn_export_catalog_guard` and `<target-data-schema>._kn_export_snapshot_guard`.
The tenant relation name starts with underscore, outside current user collection grammar
`^[a-z][a-z0-9_-]*$` (Core collections.rs); user tables use collection names, so an
unreserved `kn_export_snapshot_guard` would collide. Register its exact migrate-owned
identity in reconcile; exclude only that verified infrastructure relation from orphan
reporting. Never adopt/drop a preexisting user table by name. The catalog name is likewise
reserved in the platform infrastructure registry. The tenant relation name is fixed; the schema comes only from the existing trusted TenantScope
registry, never request SQL/name input. The preparation quotes validated identifiers using
kn-db's existing SchemaName discipline; no arbitrary relation list or search_path resolution.
The catalog relation protects required platform definition/schema/exposure inputs and export
limits. The target relation protects tenant configuration/authorization/provenance inputs.

The closed SQL program, on the same pinned backend, is:

1. BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY. Only utility SET LOCAL ROLE/timeouts may
   precede the next two operations. In particular NO SELECT set_config, role/TxId assertion,
   registry lookup, schema existence probe, advisory-lock query or helper query may precede
   both utility locks. Configure the driver so hidden initialization queries do not do so.
2. LOCK ONLY the catalog guard IN SHARE MODE, then LOCK ONLY the exact target guard IN SHARE
   MODE. These are utility statements BEFORE the first MVCC query. Missing/mismatched guard
   relation, deadline or lock failure aborts the attempt; do not create/probe/repair it here.
3. Establish the snapshot by reading the fixed required platform program. It may read bounded
   setting_definition key/schema/default/exposure/scopes/owner facts required by registered
   schema-from sources, and only the fixed export-limit setting values below. No vault,
   arbitrary resource/key/executor, raw other-tenant rows or general platform settings dump.
   The only actor/target platform facts are the exact target tenant's ID/data-schema/status/
   incarnation and EXISTS current platform_admin for that verified tenant+actor, if disclosure
   requires it. Capture the two locked relation identities after locking and bind them to the
   immutable target/TxId; a public TenantTx must not gain ad-hoc access to platform tables.
   Read required package_state version/package_hash facts in this same platform program;
   after narrowing compare tenant package_install version/package_hash with this binary's
   registered schema/owner fingerprint. Same version string alone is not schema equality.
   Unknown/mixed deployment schema or install-in-progress refuses503, not a guessed schema.
   Select bounded definitions once, freeze the resulting owned map, and use it for EVERY
   schema-from/reference/exposure lookup. Never consult the live registry again.
4. Take17's target shared metadata fence; any current29 UI fence needed by the completed
   registration plan is acquired in its universal position before metadata. Because both
   utility guards already exclude relevant writers, this query cannot establish a pre-writer
   snapshot. Capture follower epoch/ticket, then irreversibly reset role/bind EXACT target and
   narrow to read-only noDDL TenantTx. Utility SET LOCAL binding is preferable; a query here
   is permitted because the protected snapshot is now intentional.
5. Under that SAME snapshot, verify current tenant ID/data-schema/incarnation/status, current
   subject/profile/API_ACCESS, nonportal VIEW_SETUP and CUSTOMIZE_APPLICATION, R and complete
   installed bundle; combine only the same-snapshot target/platform-admin proof above.
   Prove captured target relation belongs to this current immutable tenant schema; a stale
   trusted cache is a routing hint, never admission. Missing/unknown/mismatched facts refuse.
   Project current READ and field visibility directly from these rows using the approved
   Core-owned evaluator. This shared same-snapshot field boundary is an explicit prerequisite:
   use approved current visibility semantics; any new24 semantics must await24 approval.
   No ad-hoc export-only evaluator or assumption that14 R certifies FLS. If that boundary
   cannot prove complete visibility, refuse rather than invent an allow/default bypass.
   No cached permission bag, RPC or second pool checkout under guards.
6. Read bounded tenant rows, graph, grants, provenance, nested portable references and schema
   sources through TenantTx. Select options may not bypass disclosure of required metadata.
   Whole/selected export is all-or-refusal: masked values or an omitted denied dependency are
   not a complete export. An explicitly excluded dependency is an authorized external
   requirement, not an authorization workaround. Never use UUID fallback on an unresolved key.
7. Materialize the bounded exact file set while retaining the guards; recheck lifecycle ticket,
   epoch and bundle identity before ending the read transaction. No successful response bytes
   stream before all checks/hashes succeed. Commit/finish read-only, then release the already
   checked immutable bounded buffer. Loss/error/uncertain finish discards it and returns503.

Admission is current at its fenced linearization point, not a claim that later revocations
cannot occur after completion. No request fill, stale/last-good bundle, fabricated global
catalog revision, multi-request pagination snapshot or cross-transaction lock transfer.
The original finite deadline covers checkout, both utility locks, SQL, narrowing, transforms,
hash and finish. Existing service deadline is an upper bound, never refreshed per phase.
Cancellation/drop/timeout poisons incomplete reset and closes/discards the connection rather
than returning uncertain privileged state. Transaction-level locks disappear with rollback;
no session state is trusted. Pool capacity one and transaction-mode PgBouncer are required tests.

### Universal writer footprint and ordering: NEW prerequisite

Every affected writer acquires ROW EXCLUSIVE on its complete guard footprint BEFORE29 UI,
17 metadata, LAST_ADMIN, user/row locks and tenant DDL. A plan that drops/replaces a guard
relation or its containing schema MUST instead take ACCESS EXCLUSIVE on every affected20
guard at this SAME original prefix, before any lower lock. Never acquire ROW EXCLUSIVE then
upgrade after metadata: two compatible writers can otherwise form a schema-drop/metadata
lock cycle. The completed footprint records each guard's strongest required mode upfront.
ROW EXCLUSIVE writers remain compatible
with each other; a SHARE export blocks only protected writes. A tenant-only writer needs its
one tenant guard; a platform catalog/definition/exposure/export-limit writer needs catalog;
a compound writer acquires catalog first if needed, then all tenant guards in canonical tenant
UUID order. Universal order is **20 catalog → sorted20 tenant guards →29 UI → sorted17 metadata
→ LAST_ADMIN → lower row/user/DDL order**. No late guard acquisition in a trigger/hook after
an existing security lock. Triggers assert required ownership, never repair an incomplete plan.

| Actual writer boundary | Required integration / proof |
|---|---|
| Pipeline create/update/delete, _define, history revert, grants/profile/subject/tenant status | Early completed footprint, including cascade/dependants; guard before existing metadata fence. Include profile-field-permissions even when14 head does not advance. |
| Identity17 command/finalB/redemption or any direct security-table writer | Same shared database guards before existing metadata/user locks; a Core-only audit cannot certify this path. No late SQL-trigger acquisition. |
| Settings put/delete (platform/tenant), generic setting-values and revert | Protect source definitions/schema/exposure/defaults and values; actual fenced write revalidates schema. Pre-transaction value_ok/live registry is insufficient. |
| Loader::install, package upgrade, platform files, tenant provisioning | Infrastructure closed plan acquires all guards before UI/metadata/DDL; source/provenance/schema changes and outbox commit atomically. New tenant creates its guard in migrate-owned lifecycle before readiness. |
|08 metadata /31 plan-apply, compound package+DDL+settings | Preserve legitimate atomic mixed jobs through owning coordinator. Preplan complete affected targets; unexpected footprint rolls back/replans within original deadline, never split the transaction or silently reject the job forever. |
| Tenant delete/schema drop, restore/reconcile | Destructive guard/schema lifecycle takes ACCESS EXCLUSIVE upfront; ordinary protected changes use ROW EXCLUSIVE, never a late upgrade. Acquire target guard early; drop/replace cannot race an export's relation identity. Restore quiesces writers and rotates lifecycle/incarnation before readiness; reconcile never repairs during an export request. |
| Future registered type/schema-from producer | Registration requires guard footprint, bounded reader and annotation conformance. Missing integration prevents export readiness, not best-effort omission. |

Existing Loader per-tenant installs and later platform package_state transaction retain their
actual transaction boundaries: guard each completed plan independently; never hold a parent
transaction while checking out a child on pool1. A partially installed/mixed package fingerprint
refuses export until coherent, rather than inventing an all-tenant atomic install.

These relations, SDK mode, lifecycle checks and universal writer participation are NEW work.
Independent exact-head SPEC review verified the proposed cross-slice order; actual writer/PG/PgBouncer proof remains required before implementation is accepted. A migration
or direct writer that bypasses guards invalidates the design; do not claim a counter/hash fixes it.

## 3. Bounded reader and wire refusal

Proposed platform-only integer definitions (exposure platform, no tenant/user override) bound
infrastructure work. Defaults are conservative engineering proposals requiring load evidence;
minimum1 except depth minimum8. No value grants authority or changes selection semantics.

| Setting | Default | Protocol maximum |
|---|---:|---:|
| export.max-items | 10000 | 100000 |
| export.max-files | 40000 | 400000 |
| export.max-content-bytes | 16777216 | 134217728 |
| export.max-response-bytes | 33554432 | 268435456 |
| export.max-graph-edges | 100000 | 1000000 |
| export.max-schema-nodes | 100000 | 1000000 |
| export.max-schema-depth | 64 | 128 |
| export.max-platform-definition-bytes | 4194304 | 16777216 |

Read keyset pages/streams with at most remaining-items+1 rows, stable unique identity ordering
inside the single RR snapshot. Enforce field/row octet limits before fetching an arbitrarily
large cell; aggregate count/length queries themselves retain the deadline. Count logical input
bytes, annotation nodes, graph edges and checked allocation sizes while walking, not after
fetch_all/cloning. Count manifest/overlay/sidecars in generated totals and JSON escaping in a
separate response-byte accumulator. A bounded serializer buffers at most limit+one proof byte;
reject rather than truncate or paginate. Compiler/schema cache allocation must also be bounded.

Proposed errors for Protocol review:503 EXPORT_LIMIT_EXCEEDED (safe limit name, no value/key),
422 EXPORT_REFERENCE_UNRESOLVED,422 EXPORT_PATH_UNREPRESENTABLE and403 EXPORT_INCOMPLETE_VISIBILITY.
All use standard JSON:API titles/status, no data/files and no forbidden target label/value;
reference/path errors are emitted only after disclosure admission. Current-auth/lifecycle
unusable is503 UNAVAILABLE. Client malformed options retain existing400 INVALID_PAYLOAD.
No API/export/limit error code is asserted published by this spec.

### Strict portable builder boundary

Current diagnostic `config::build` can skip rows lacking a natural key, overwrite duplicate
`(type,key)` entries in its map, or fall back to nested UUIDs. Export MUST use a distinct strict,
bounded builder: retain row identity through key derivation, refuse missing/nonrepresentable
keys and duplicate `(type,key)` BEFORE insertion, and resolve every portable reference without
UUID fallback. Otherwise a superficially complete manifest can silently lose an authorized
row. X09 requires injected missing-key, duplicate-key, missing-reference and schema-from
closure-change refusals before any publication; no partial successful tree or truncated set.

## 4. Full paths, annotations and exact inventory

Short item paths now prefer the readable spelling defined in p2/20. The original 180-byte
token-aligned chunk encoding remains the fallback and is accepted on read. Relative format path cap
becomes8192 ASCII bytes with64 chunks, not the former unproved4096. Type names must match the
registered portable lowercase type grammar, at most63 ASCII bytes; reserved device aliases
are refused. Environment label is exactly `^[a-z][a-z0-9-]{0,62}$` (max63), and remains prefixed
`e~`. Every encoded item directory remains prefixed k~, including later device-like chunks.
No Unicode normalization, truncation, second decode or hash substitution for item keys.

Source-domain audit at Protocol4444358 has14 config schemas: profiles.name max255; fields key
recurses collectionId+name max100 each; profile-field-permissions recurses profile+field;
profile-object/profile-system grants recurse profile+target; message-templates key100+locale35;
setting-values tenant scope+setting key128; other direct keys≤100 except field-types50.
Even conservatively treating declared string maxima as4-byte Unicode (rather than relying on
narrower runtime collection/field validators), the largest current recursive key≤455 scalars
plus separators yields5466 encoded key bytes and a conservative5594-byte complete path
(31 chunks, at least178 payload bytes per maximal nonfinal chunk, full type/prefix/leaf overhead).
The executable source-domain audit below confirms all14 actual generated schemas.8192 covers these current domains,
including chunk/type overhead. New recursive/unbounded key domains MUST supply a registration
bound/fixture or export refuses before writing. Neither64 chunks nor an encoding alone proves
an actual checkout parent/filesystem can represent the full path.

Sidecars use `sidecars/s~<sha256>.EXT`, where EXT matches `^[a-z0-9]{1,12}$` and SHA256 hashes
exact ASCII domain `kn-config-sidecar\0v1\0`, followed by three unsigned64-bit
big-endian byte-length/exact-UTF8-byte fields in order(type,key,RFC6901 pointer). Manifest binds the
FULL tuple, path, extension, bytes and content hash; distinct tuples colliding on a path refuse.
This bounded sidecar name does not hash item keys. Environment-extracted sidecars retain their
original item pointer; no pointer normalization or raw pointer embedded in filenames.

Add authoritative FieldSpec `sidecar:{extension}` and generated `x-kn-sidecar` together, with
schema validator/walker ownership and vectors. Initial real producer annotations are current
message-templates `html`→html and `text`→txt, and declared formula.expression→formula where
that authored string is represented. Never infer language from mediaType, move subjects by
length, or invent authored Cedar from compiled policy. Conditional/schema-from annotations
are evaluated on original logical values, not placeholders. Manifest's closed effective plan
records `(type,key,pointer,kind,schemaHash,sidecarPath?)`; hydrate listed exact positions once,
validate logical08 schema, recompute and require the identical effective plan. Nested outermost
env wins; sidecar inside env applies after env restoration. A string can be both env+sidecar
through this ordered plan; duplicate same-kind pointer or inconsistent schema hashes refuse.
Literal marker-shaped authored objects outside the declared plan stay ordinary data.

The type→schemaHash map retains08's static generated type-schema hash. The effective plan's
schemaHash is a DISTINCT resolved-closure hash: SHA256 over08 canonical compact JSON of
`{typeSchemaHash,resolvedSources}`. `resolvedSources` is the complete bounded, same-snapshot
schema-from closure, each closed entry `{type,key,pointer,schemaHash,contentHash}`; hashes are
64 lowercase hex, contentHash hashes08 canonical logical source JSON, and entries sort by
unsigned UTF8 bytes of `(type,key,pointer)` with duplicates refused. Recursive sources include
all transitive selected schema values, not just the static type schema or first source. Missing,
cyclic, unauthorized or unbounded resolution refuses the whole export. Manifest records this
closure so hydrate can resolve the identical authorized source set and recompute the hash and
annotation plan before accepting content; altered source annotations cannot reuse an old plan.
Never replace the static08 schemaHash API meaning with this effective closure hash.

[Sidecar hash vectors](fixtures/20-sidecar-hash-vectors.json) pin the domain/length framing
only, including Unicode and escaped pointer bytes. They are not semantically complete export
fixtures or proof of a shared runtime codec.


Manifest `files:[{path,bytes,sha256}]` data-file inventory equals EXACT emitted paths other than config-tree.json: no extra,
missing, duplicate, case-fold duplicate or file/directory-prefix collision. Every listed item,
overlay, sidecar and plan reference resolves exactly once; recompute bytes/SHA256. Manifest
itself participates once in the unchanged domain/BE-u64 aggregate digest. Wrapper excluded.
Existing digest fixtures remain byte-for-byte unchanged and are only hash-primitive evidence.

## 5. Atomic filesystem publication capability

The CLI opens/anchors the existing destination parent once, validates its identity, then uses
only single-component handle-relative operations. Resolving an existing parent may follow an
operator-selected OS alias once; subsequent substitution must not redirect that anchored
handle. Destination leaf and all created descendants never follow symlinks/reparse points.
Reject unsupported parent permissions, path/unit/component limits or filesystem capabilities
before creating a successful destination. Full absolute Windows UTF16 length includes parent,
stage name, all relative components and sidecar suffix; long-path policy is not assumed enabled.
Unix handle-relative traversal may support trees whose concatenated syscall path would exceed
PATH_MAX; no operation may concatenate and silently fall back to a failing/unsafe whole path.

Require a destination parent owned by the invoking principal and not writable by untrusted
principals (Unix no group/other write; equivalent Windows DACL), or refuse before staging.
The contract protects concurrent destination contenders and namespace changes outside that
private boundary; it does not claim protection from a malicious process with the same OS
principal/admin rights, which can already modify that principal's files.

Create a random exclusive private sibling CONTAINER (0700/equivalent ACL), anchor its handle,
then create the publish-tree as an inner leaf. Files are0600/equivalent private ACL. Source
publication uses the container HANDLE plus that inner leaf, never the mutable outer container
pathname. An outer-parent writer cannot substitute the inner leaf inside this private boundary.
Own both identities; failure cleanup is handle-relative and must preserve a substituted outer
name. Validate all files and manifest/digest; flush file data and directory metadata where
supported. Publish the COMPLETE
directory with one exclusive same-filesystem move. Never ordinary rename-after-exists-check,
copy/merge/EXDEV fallback, shell command, delete-existing, link/unlink directory substitute or
nightly-only std API on the pinned stable toolchain.

| Adapter | Required primitive / proof, not an existing implementation claim |
|---|---|
| Linux local supported filesystem | Safe rustix handle-relative renameat_with(NOREPLACE), capability-tested; reject ENOSYS/EINVAL/unsupported flags, never fallback. |
| macOS local supported filesystem | The same safe rustix1.1.5 renameat_with(NOREPLACE) maps to anchored renameatx_np(RENAME_EXCL); missing primitive returns NOSYS with no flagged fallback. Actual APFS/race proof pending. |
| Windows local supported filesystem | Safe handle-relative non-replacing directory move, anchored no-reparse identities/private ACLs and wide paths; dependency/API audit remains required. |
| Network/other filesystem or missing safe adapter | Explicit unsupported failure, existing destination preserved. No false portable-success promise. |

Linux, macOS AND Windows are required delivery targets; the missing safe Windows adapter
audit and native OS proofs are blockers, not optional platform cuts. An unsupported particular filesystem
is a truthful refusal, not permission to ship without either required OS adapter.

[Stable std::fs::rename replaces targets](https://doc.rust-lang.org/std/fs/fn.rename.html);
[cap-std Dir::rename](https://docs.rs/cap-std/latest/cap_std/fs/struct.Dir.html#method.rename)
also replaces them. Linux's [safe rustix API](https://docs.rs/rustix/latest/rustix/fs/fn.renameat_with.html)
covers Linux/macOS through its platform backend. The pinned rustix1.1.5
[Apple flag mapping](https://github.com/bytecodealliance/rustix/blob/v1.1.5/src/backend/libc/fs/types.rs)
and [syscall implementation](https://github.com/bytecodealliance/rustix/blob/v1.1.5/src/backend/libc/fs/syscalls.rs)
show that this is a real safe API candidate, not a new local unsafe wrapper. Windows adapter
selection and all native OS race tests remain technical implementation prerequisites, not user decisions.
Current cap-std Windows rename concatenates handle-derived paths then calls std::fs::rename;
that is not proof of the required handle-relative exclusive operation. A reviewed safe
upstream/third-party extension exposing source-handle + destination-parent-handle + leaf with
replacement disabled is required; no in-workspace unsafe workaround or joined-path fallback.
No support status is claimed before the actual adapter passes native OS/filesystem tests.

Before publication cancellation/failure cleans only the owned stage/container identities. If its name is
substituted and safe cleanup cannot prove identity, preserve the substitute and report an opaque
owned-stage cleanup failure with nonzero exit; preserving owned residue is safer than deleting
a substitute. Never recursive-remove a pathname. After successful atomic move,
never delete the destination on later cancellation/flush-report failure. It is a complete
verified tree; a parent-directory durability/response failure reports outcome uncertain with
nonzero exit, not partial-success and not automatic retry. Exit0 requires completed publication
and supported durability acknowledgements; power-loss guarantees are limited to the tested
filesystem, not an unqualified promise of universal crash durability.

## 6. Required adversarial proof map (all runtime evidence pending)

| ID | Trigger | Required real proof |
|---|---|---|
| X01 | Writer holds guard, export starts, writer commits before export gets guard | PG first snapshot sees committed new auth/catalog; instrument assertion that no prior query ran. Ordinary begin_tenant_read negative control demonstrates the stale-snapshot hazard. |
| X02 | Platform schema-from edit + tenant value/graph/provenance edit | Same physical RO-RR old-or-new coherent output or503, no mixed definition/value; both topology replicas. |
| X03 | Profile/field-grant/tenant status/current R revoked during setup | Writer fence ordering; no masked complete export, old bundle/ticket or field authority reuse. |
| X04 | Every writer boundary in matrix, including compound install/apply/revert/DDL/delete | Missing early guard fails; positive atomic mixed operation succeeds without lock inversion. Two-connection ordinary writer versus schema-drop/guard-replacement/reconcile/restore proves upfront ACCESS EXCLUSIVE, no RowExcl→AccessExcl upgrade cycle. |
| X05 | Pool1, PgBouncer transaction mode, cancel at every role/binding/lock/finish await | No second checkout, no deadlock/budget refresh, no leaked lock/role/tenant/noDDL state; next borrower clean. Compile-fail proofs prevent privileged escape/RW conversion. |
| X06 | Large cells/rows/edges/schema/JSON escaping and arithmetic overflow | Limit reached during bounded work, no unbounded fetch_all;503 no partial bytes/side effects. |
| X07 | Longest recursive Unicode keys, later device chunks,8192 boundary/deep parent | Actual shared codec exact reversible output; actual supported OS full-path create/publish/refuse, no hash/truncation. |
| X08 | Conditional/schema-from/env-root/array/null/literal markers + CRLF/empty sidecars | Actual shared hydrate then logical schema exact equality, effective plan equality; malicious plan/collision refused. |
| X09 | Extra/missing files, case/prefix collision, altered manifest/digest/frame length | API/CLI refuse before writes; real digest oracle agrees unchanged framing vectors. |
| X10 | Two actual CLI processes publish same new destination | Exactly one0/one1; winner complete digest-valid tree, no overwritten target/owned residue. Black-box draft added; deterministic paused publish race also required internally. |
| X11 | Directory/symlink/reparse substitution at publish and cleanup | Native OS controlled barrier tests preserve contender/substitute; handle identities prevent traversal. |
| X12 | Crash/cancel before/after exclusive move, disk-full/fsync/EXDEV/unsupported flags | No successful-looking partial destination; owned-stage cleanup only, complete post-move tree retained and ambiguous outcome reported without retry. |

Independent SPEC review assessed snapshot-before-lock, all-writer participation, privileged
fixed program, full-path adapters and fault map at the exact reviewed head above. Craig approved
Q1/Q2 on2026-11-03. Production implementation review must still verify these mechanisms. New tests here are draft executable contracts, not passing
export runtime or a claim that proposed protocol errors/settings already exist.


## 7. Windows safe dependency research and proposed capability API

Source audit on 2026-11-03 found no verified existing drop-in safe directory publication API.
This is a concrete dependency/API prerequisite, not permission to cut Windows or add local FFI.

| Candidate | Source-backed outcome |
|---|---|
| fs_at0.2.1 | Safe handle-relative `OpenOptions::open_dir_at`/`open_at`, no-follow and Windows security attributes already exist; public method inventory has NO rename. Best candidate for an upstream capability extension, not an existing solution. |
| cap-std4.0.3 | Public Dir::rename replaces targets; Windows backend obtains concatenated paths then std::fs::rename. Not exclusive anchored publication. |
| renamest0.1.3 | Windows exclusive rename uses MoveFileExW pathname arguments; no source/destination directory capability. Reject for this boundary even though no-overwrite itself is native. |
| WinSafe HFILE | Safe file handles/operations exist, but reviewed current public HFILE source has no SetFileInformationByHandle/rename API. No invented method. |
| Microsoft OpenVMM lxutil::windows::util::rename | Real safe source-handle+parent-handle NT rename demonstrates feasibility, but its current code always sets replacement TRUE; reject as a no-overwrite dependency. |
| windows-sys0.61.2 / ntapi | Native bindings are unsafe at the caller. No local raw FFI/allow(unsafe_code) exception is authorized. |

Recommend a small upstream **fs_at capability extension** rather than importing an unrelated
application's durability stack or weakening the boundary. Proposed typed API (NOT currently
published) is `rename_directory_noreplace(source: &OwnedDirectory, destination_parent:
&OwnedDirectory, leaf: &SingleComponent) -> Result<PublicationOutcome>`. Only no-follow,
validated ordinary-directory constructors issue these capabilities; callers cannot assert
policy by wrapping an arbitrary raw handle. The implementation owns any unsafe/native ABI
inside the separately reviewed dependency; Kelta consumer code retains unsafe_code=forbid.
No Kelta-local unsafe shim, raw executor, raw handle constructor or code20 implementation is
introduced by this extractor.

The provider's closed operation must verify ordinary-directory/no-reparse source and parent,
private source and trusted destination-parent ACLs, and retain exact source DELETE authority,
destination parent handle/identity and same local-volume identity; validate the single UTF16 leaf including checked
byte length; issue native `NtSetInformationFile(FileRenameInformation)` against the opened
source with `RootDirectory` equal to the held destination parent and `ReplaceIfExists=FALSE`.
No absolute/process-CWD destination, name re-resolution of source, POSIX replacement flag,
copy fallback, remote filesystem support guess, or automatic mutation retry. Unsupported native
operation/volume fails closed. Typed outcome distinguishes definitely not published, complete
namespace publication awaiting durability, and uncertain result; the outer owned-stage guard
must never delete the destination after the latter two outcomes.

[fs_at's actual API](https://docs.rs/fs_at/0.2.1/fs_at/struct.OpenOptions.html) supplies the
existing safe relative-open foundation. The actual
[OpenVMM user-mode source-handle/parent-handle implementation](https://github.com/microsoft/openvmm/blob/main/vm/devices/support/fs/lxutil/src/windows/util.rs)
is mechanism feasibility evidence only (its replacement-enabled policy is rejected). Microsoft's
[FileRenameInformation contract](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information)
defines held-parent resolution and failure on existing targets when replacement is disabled;
[NtSetInformationFile](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntsetinformationfile)
defines the source-handle DELETE requirement. The provider must test user-mode NT behavior on
the supported Windows releases; do not infer it from a Win32 wrapper's variable RootDirectory
support or from a kernel declaration alone. This is feasibility/source evidence, not a passing
Windows adapter. Before build: review/pin the upstream API+dependency and run actual NTFS
long-path/private-ACL/reparse, existing file/directory, two-process contender, source/parent
replacement, cross-volume, cancellation, cleanup-identity and durability/ambiguous-outcome tests.
A different safe dependency is acceptable only if it proves this exact closed operation.
