# P2.20 independent technical review contract

Original review of the existing [export proposal](20-config-tree-export.md), 2026-11-03.
Next-only reviewer distinct from the Java-reading extractor. Not product approval,
implementation, protocol publication or passing export evidence.

## Original source findings (resolved at SPEC level; runtime proof pending)

1. **Full paths, not only components.** Core `core-model/src/kernel.rs` permits profile
   names with255 Unicode scalars. A255-emoji name gives3060 encoded payload bytes and a3129-byte
   relative item path under the proposed180-byte chunks. This is representable by the format's
   original4096-byte bound but not every destination/filesystem. Check every registered key
   domain, composite keys, sidecar suffixes, destination parent and temporary stage path.
   Recommend an environment label grammar `[a-z][a-z0-9-]{0,62}` instead of an unbounded label.
   This recommendation changes the draft label language and must be reflected in protocol
   before approval. Never shorten/hash an item key to make it fit. Unsupported destinations
   fail whole export with a reviewed path/filesystem error before publication.

   Windows support needs explicit wide/long-path handling; default path limitations are not
   removed by a portable component encoding. See [Microsoft's path requirements](https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation).
   Operating-system/filesystem support remains a tested capability matrix, not a promise
   that every legal tree fits every checkout parent.

2. **Exclusive publication and identity-safe cleanup.** Hold an anchored destination-parent
   handle; create a private owned sibling stage, regular files only, without following
   descendant links. Unix stage0700/files0600; Windows requires equivalent private ACLs,
   not an assumption that Unix mode bits protect it. Validate/flush files and directories,
   then make one supported exclusive same-filesystem directory move. An existence check
   followed by ordinary rename is not exclusive publication. Do not copy on EXDEV or fall
   back when the filesystem cannot provide the guarantee. Cleanup must operate on the
   owned stage identity; never recursively delete a substituted path.

   Linux's [RENAME_NOREPLACE](https://man7.org/linux/man-pages/man2/renameat2.2.html)
   requires filesystem support. Apple's [system header](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/stdio.h)
   declares `renameatx_np` and `RENAME_EXCL`; the adapter still needs actual filesystem/race
   tests. Microsoft's [directory-move contract](https://learn.microsoft.com/en-us/windows/win32/fileio/moving-directories)
   requires a nonexisting target on the same drive. These are adapter candidates, not proof
   of a complete safe Rust implementation or crash durability. Identify a safe API compatible
   with the workspace's unsafe-code prohibition before implementation.

3. **Bound reads before materialization.** Current `core-metadata::config::load` calls
   fetch_all per type, then constructs/clones forms and graph. A response-byte cap checked
   afterward does not bound that work. Require bounded SQL reading plus cumulative items,
   logical bytes, graph edges, annotation nodes/depth and generated file counts during work.
   Count manifest/overlay/sidecar output too. Bound serialized JSON response bytes separately:
   JSON string escaping can expand content substantially. Use one finite request deadline
   and cancellation across all reads/transforms, not a fresh timeout for every query.
   Candidate setting names are `export.max-items`, `export.max-files`,
   `export.max-content-bytes`, `export.max-response-bytes`, `export.max-graph-edges` and
   `export.max-schema-depth`. Defaults/ranges require capacity evidence before approval;
   none are implemented or justified merely by naming them here.

4. **Complete current-authority tenant snapshot.** Current config API snapshot uses normal
   begin_tenant READ COMMITTED. Export needs a dedicated authoritative read-only repeatable
   snapshot for selected rows, graph, provenance, portable references, tenant/profile/status
   and fresh field-grant facts, plus14's pinned policy/metadata admission and publication
   fence. Refuse the whole export when complete selected content or required references are
   unreadable. Do not call a masked/partial tree complete. Current compiler-input revision
   omits profile-field-permissions; current access::load reads FIELD_GRANTS separately.
   The14 head alone therefore cannot certify field authority. Reuse24's eventual typed
   field boundary or review a shared same-snapshot admission contract; do not duplicate an
   incompatible FLS implementation inside export. No transient pool acquisition while a
   held tenant transaction can deadlock a one-connection pool.

5. **Platform schema-from is outside the tenant snapshot today.** `DefinitionRows::row`
   consults the live settings registry separately for each lookup. Freezing that registry
   once avoids internal churn but does not prove authoritative tenant/platform coherence.
   Select either a reviewed same-snapshot catalog reader for required definition/exposure
   facts, or an authoritative versioned platform catalog observation with monotonic revision
   verified across export and incremented by every writer. No such catalog revision proof
   was found. updatedAt, a cache hash or two equal unrelated observations is not a substitute.
   Do not claim current08 snapshot primitives already solve this boundary.

6. **Own annotations and hydration branch semantics.** Current FieldSpec owns environment
   and mediaType but no sidecar annotation. Change the owning producer metadata, generated
   schema, protocol vocabulary, validation and shared walker together. Actual candidates:
   Notify template html/text; formula.expression with its own declared neutral extension
   (not CEL inferred from Cedar). Do not invent an authored Cedar producer from compiled
   policy data. Sidecar paths need a bounded definition, including arbitrary/deep RFC6901
   pointers. A proposed fixed-length pointer-hash name must bind full(type,key,pointer,path)
   in the manifest and refuse a collision; this does not permit hashing item keys.

   Schema walkers select conditional branches using logical values; placeholder objects
   may select different branches. Proposed file-form manifest records an effective annotation
   plan(type,key,pointer,kind,schemaHash). Parse bounded closed representation and listed
   substitutions, hydrate exact positions once, validate logical schema, then recompute and
   require that exact plan. Outermost environment extraction occurs first; sidecars inside
   overlays retain the original item pointer. Literal marker-shaped authored objects outside
   the plan remain ordinary data. Review cross-kind collisions and malicious annotation plans
   before accepting this recommendation as a protocol.

7. **Digest and manifest inventory.** The main proposal now fixes draft domain/BE-u64 byte
   framing and data-only vectors; the API case independently hashes actual returned files.
   Semantic validation still must compare the manifest's entire data-file record set,
   byte counts/hashes and sidecar/overlay bindings with exactly the emitted set. Reject extra,
   missing, duplicate and prefix-file/directory collision paths before CLI writes. Framing-only
   vectors are not valid complete-export examples or a running shared codec.

## Required new proof fixtures

- Longest legal Unicode profile/composite key, deep checkout parent and longest sidecar;
  unsupported filesystem failure preserves destination and leaves no owned residue.
- Real directory and symlink created after preflight but before publication; each remains
  untouched. Substitute the temporary name before cleanup and preserve the substitute.
- Paused tenant/profile/field-grant/schema-from edits and catalog changes: coherent old/new
  result or503, never mixed values, masked success or stale-policy publication.
- Large row/graph/schema/escaped-content inputs hit limits while bounded work is in progress,
  before fetch_all/cloning can allocate the unrestricted state.
- Conditional/schema-from/root environment annotations, RFC6901 slash/tilde, literal markers
  inside overlay payload, empty/CRLF sidecars, missing/extraneous files and conflicting plans.
- Altered manifest record/hash/count, prefix collisions, checked length overflow and wrapper
  reordering; the latter never changes the digest of the same file set.

Existing CLI cases cover preexisting targets, not publication races. Existing15 draft cases,
types/discovery and the added digest oracle are not executed export/CLI/SQL/race evidence.
Changing an environment label necessarily changes overlay paths, manifest and aggregate
digest; preserve base item files and hydrated logical values, not literally every other byte.
Resolve these technical blockers and publish reviewed protocol before Craig's product choices.


## Concrete follow-through packet —2026-11-03

[20-snapshot-format-contract.md](20-snapshot-format-contract.md) proposes exact resolutions
for all seven areas and preserves X01–X12 runtime/OS proofs as pending. It identifies the
additional RR snapshot-before-advisory-lock hazard, fixed no-query-before-utility-lock SDK
program, distinct scoped RO-RR authority and universal all-writer footprint. Independent
review must assess that NEW cross-slice prerequisite; existing17 writable RC/29 proposed RC
must never be presented as20 read-only RR. Source-domain arithmetic covers all14 actual
Protocol4444358 generated types with a conservative5594-byte maximum, so the proposed format
cap is8192, not an assumption that all legal keys fit4096. Linux/macOS/Windows remain required;
safe Windows exclusive-publication adapter still needs API/dependency audit; Linux/macOS
have a source-audited rustix candidate, with all native OS proofs still pending. No new product question is inferred from an unresolved engineering adapter.


## Exact-head SPEC closure and product approval —2026-11-03

Independent Next-only security reviewer completed re-review at
`d7e84fdfc1872b62fbca775ae8c382919395a6a6`: destructive guard DDL now takes ACCESS
EXCLUSIVE at the original prefix, closing the lock-upgrade P1; no further design-level
security blocker was found. Craig subsequently approved main-spec Q1 and Q2 recommendations
on2026-11-03. This records SPEC review, not implementation/runtime certification.

The Windows safe capability extension remains NEW dependency/API work, not an existing drop-in.
All X01–X12, native Linux/macOS/Windows race/publication tests, PostgreSQL/PgBouncer snapshot
and cancellation/pool1 proofs, protocol publication and field-authority prerequisites remain
pending. Status remains Not Built; no deployed/roundtrip/OS/provider pass is claimed.
