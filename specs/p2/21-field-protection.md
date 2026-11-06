# P2.21 — Field protection

> **Status:** ⚪ Draft: product decisions Q1–Q3 recorded 2026-11-06; technical contract and test matrix complete against current source; independent security review recorded in Annex D; awaiting Craig's approval. Craig's merge of this PR is the approval. Not implemented: do not build from it until merged.
> **Repos:** kn-protocol, kn-core, kn-sdk-rust (`kn-db`), kn-dev (`kn`, acceptance); consumers kn-sdk-web, kn-shell.
> **Extractor:** root, 2026-11-03; completed 2026-11-06. These sessions read reference Java or its spike: a distinct session implements this slice.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`. Vectors: spike g at `ef88109646df22b979fea913a0791732a4f6e0df`.
> **Source checked:** kn-core `c30839a`, kn-sdk-rust `946226d`, kn-identity `1244771`, kn-protocol `16ebb01`.

## 1. Scope

Inventory rows `core.authz.field-encryption`, `core.authz.server-only-fields`, and the
classification requirement assigned to this slice. The rows' `status: complete` describes
today's Kelta, not Kelta Next.

Three independent attributes of a field, over its logical type:

- **`encrypted`**: the stored value is ciphertext. An authorized reader still gets the value; an
  encrypted phone stays a phone. There is no `ENCRYPTED` field type.
- **Server-only**: the value is never served, to anyone, on any path.
- **`classification`** (`pii`, `sensitive`, `secret`): metadata with its first enforcement uses.

Not here: field-level Cedar grants (24; server-only is the ceiling above them), masking, owner
scope (25), the credentials vault (Phase 3), an external KMS, blind indexes, and sealed or
searchable user history (30, 32).

**What the encryption protects against.** A reader of the database, a replica, a backup, the
outbox table or the event streams who does not hold `KELTA_ENCRYPTION_KEY`, which includes SQL
injection under the app role. It does not protect against a compromised `kn-core` process or
a holder of the key. Someone who can write the database can make a value unreadable (R3 limits
that to the one value), and can put an older ciphertext of the same record and field back (no
version is bound; Annex A). The database still
sees a value's length (exactly, for variable-length types) and whether it is null.

**What today's code has.** `FieldSpec.server_only` exists, but no shipped collection sets it and
`UserField::spec()` hardcodes `false` (`core-storage/src/definition.rs:116`), so it has never
protected a tenant's data; p1/08 lists its tests as having no subject. `store::row_json` still
reads server-only columns into the generic `Record`, and later filters strip them. Encryption,
classification and a field-level crypto boundary do not exist. p2/17's identity envelope is the
one AEAD in the platform (`kn-identity/src/delivery/crypto.rs`, aws-lc-rs).

## 2. Behavior

| # | Rule | Evidence / boundary |
|---|---|---|
| R1 | `encrypted` and `classification` are field attributes. The logical type, its validation and its schema are unchanged. `ENCRYPTED` stays a refused type. | Phase 2 plan 21; p2/05. |
| R2 | A protected value is validated and coerced as its type, sealed, and read back in the form a plain field of that type serves: exact decimals, `null`, omission and `""` included. A datetime is rounded to microseconds, as `timestamptz` does. A JSON value is equal as JSON; `jsonb`'s key reordering and duplicate-key handling do not apply, so key order may differ from a plain field's (Annex A codec). | `store::push_value`, `StorageType::normalize`, `instant_string`. |
| R3 | Sealing is AES-256-GCM with a fresh CSPRNG 12-byte nonce and 16-byte tag. No fixed or derived nonce, no plaintext fallback, no random-key fallback; a failed seal is an internal error and commits nothing. A malformed envelope, wrong key, altered byte or key id outside the ring yields no value, on every read path, and fails only that value: the attribute is left out of its resource, the resource's `meta.unavailableFields` names it, and the request still answers `200`. Only a field the caller is served is named, and a served formula that depends on the value counts as one: a failed open is a denied input, so that formula is suppressed and named too, never computed from a missing value. `unavailableFields` merges with `formulaErrors` in `meta`. The failure is logged and counted (`kn_field_open_failures_total{reason}`) with ids and a reason, never bytes. Writing a new value repairs it, since a write never opens the old one. | `EncryptionService`; spike g; Annex A. A database writer can then destroy a value, not a page or a collection. |
| R4 | `enc:v1` and the tenant-derived `BYTEA` format stay readable through two named legacy readers with their exact original semantics, selected by the caller. Neither is reachable from a record read, and no reader falls back to another. A column of an encrypted field holds only the new envelope. | §4; spike g `RESULT.md` §4–5. |
| R5 | Past the split, no protected value is in the generic `Record` or any `Serialize` type. The parsed request body is the one `Record` that ever holds one: at the entry of a write, before any clone, hook or stage, protected values leave it for a `Secret<…>` map (Annex B), and no read path selects a server-only column. Errors, `Debug`, tracing, events, history, diffs, provenance hashes, schema defaults and examples, and config exports cannot carry it. A plaintext value reaching a log line through an internal error is a defect: `store::push_value`'s `{value}` message goes (`store.rs:209`). | Critical rule 5; C5. |
| R6 | Every read path in Annex B applies one current projection: server-only absent; encrypted opened only for a field the caller is served, under a **read** decision. A write's response is no read: it opens an encrypted value only when the caller's `Operation::Read` scope admits that record and field, and otherwise leaves the attribute out. A write-only caller gets none. Projection is current, so a stored history snapshot of a field that is server-only now is filtered at read. | `records.rs:678-704`: a write response projects with the write scope; `history::get`, `diff` return stored snapshots unfiltered; 19 and 30 consume this. |
| R7 | An encrypted value is plaintext in exactly one place: the response projection. It is not in the pipeline's `before`/`after` records, hooks, event `data` or `previousData`, history snapshots, or any index. On `UPDATED`, `changedFields` names every supplied protected field and the value is never compared, so a write is no equality oracle, and an update supplying only protected fields still emits its event. `CREATED` and `DELETED` keep their empty `changedFields` (p1/05 R5, R7). | Without this, the outbox and `KELTA_RECORDS` would hold a durable plaintext copy; `pipeline.rs:736` would otherwise see no change. |
| R8 | Filters (every operator, `isnull` included), sorts, `groupBy`, measures and the display-field lookup over an encrypted field answer `400 INVALID_QUERY` with `meta.field`, never echoing the filter value. A secret or server-only field answers exactly as an unknown field (p1/08 C15). No predicate is silently dropped, and nothing is filtered after pagination. A row condition may not name a protected field. | Q2; `grammar::query_field` is the one chokepoint; `get::lookup` goes through it. |
| R9 | A field's protection is fixed at creation: `encrypted` and the `secret` class can be neither added nor removed afterwards (`400 VALIDATION_FAILED`). `pii` and `sensitive` may change. To protect an existing plaintext field, add a new protected field, copy values through the API, then delete the old field. | C7. No in-place conversion, so no race and no half-converted column. |
| R10 | On a tenant field, `classification: secret` makes it server-only and encrypted. `serverOnly` stays refused on a tenant field (`'serverOnly' cannot be set by a tenant`), so nothing can declassify it; `encrypted: false` with `secret` is refused. A package field cannot be `secret` at all: it keeps `serverOnly`, a plaintext column with no shipped use, and may be `pii` or `sensitive`. | Q1; p1/07 §Attributes; p2/08 P10. |
| R11 | A tenant secret field is **write-only**: an API caller allowed to write the field (24) may set it, or clear it with `null` unless it is `required`. Its value is never served, and resending any value counts as a write. A package `serverOnly` field keeps the p1/03 R5 contract: a caller's value is dropped. | C4, Q4. |
| R12 | An omitted protected field is untouched by an update. `required` is judged on create and on a supplied `null`, never against an absent before-image. A revert writes no protected field. | `revert_body`; `validate.rs:76,109`. |
| R13 | `encrypted` (so `secret`) is allowed only when the field's storage and every companion's are `string` (not `many`), `text`, `integer`, `float`, `boolean`, `decimal`, `date`, `datetime` or `json`. It is refused on `uuid`, `reference`, `bytes`, `vector`, `many` storage, a `computed` or `unique` catalog entry, and the keys `PICKLIST`, `MULTI_PICKLIST`; a tenant `CUSTOM_` type follows the same test. A protected field also refuses, at create and on any later edit of either side, through every route that writes definitions (`fields`, `collections`, `collection-definitions`, config apply): `uniqueConstraint`, `uniqueConstraints` membership, display field, `immutable`, `systemMaintained`, `defaultValue`, `searchable`, `trackHistory`, `reference`. The error is `400 VALIDATION_FAILED` on the attribute's pointer. | Annex A matrix; each one is a plaintext copy, an oracle or an unbuilt transition. `field_types.rs:40` admits `uuid` and `many` tenant types. |
| R14 | `encrypted` is refused on a system collection and in a package: a system table has no `TenantTx`-bound identity and no user of it. A companion (`CURRENCY`'s `currency_code`) inherits its field's protection, column by column. | p1/07 C15; p2/05 companions are synthetic fields. |
| R15 | Classification is validated and schema-visible. `secret` as R10. `secret` and `sensitive` refuse `searchable: true`; 32 reads the class. `pii` is reported only in this slice; masking, anonymization, retention and export redaction name it as their input when built. | Plan 21; ROADMAP field classification; C8. |
| R16 | A formula may read an encrypted field; its result follows 24's dependency rule. A formula whose dependency closure reaches a secret is refused at save with `FORMULA_INVALID`, and runtime suppression stays behind it. | p2/16; `formulas.rs`; `core-api/src/formulas.rs:89`. |
| R17 | Keys come from `KELTA_ENCRYPTION_KEY` and `KELTA_ENCRYPTION_KEY_PREVIOUS`, read once at startup. Neither is a setting, a metadata value or an export. A malformed key refuses to start (`78`). Key bytes and plaintext never reach a log or error. | Rule 5, rule 6; Annex C. |
| R18 | New ciphertext is bound to tenant, collection, record, field, companion part, storage type, codec version, envelope version and key id. All come from the transaction and the resolved definition, never from the request. A copy into another slot fails to open. Legacy formats have no such binding and this spec does not claim it. | Annex A; `TenantTx::tenant`. |
| R19 | Rotating the field key loses no value and stops no record read or write: rings are read-before-write, and `kn protection rewrap` re-seals without changing a record's `updatedAt`, version or events. Identity's sealed intents keep p2/17's rule (Annex C). | Annex C. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Protection is metadata over the field's type; no `ENCRYPTED` type. | yes | Phase 2 plan; p2/05. |
| C2 | No random key when the master key is absent (FieldEncryptionService's fallback). | operator | `KELTA_ENCRYPTION_KEY` is required at startup (p1/01). |
| C3 | New writes use a versioned, context-bound envelope in a `bytea` column, with legacy readers kept apart. | storage | Spike g finding 5: `enc:v1` has no key id and no binding. |
| C4 | Tenant `secret` fields are write-only, not dropped. | yes | A silently dropped value would make the field unusable: no platform writer exists for a tenant field. Q4. |
| C5 | Store reads stop selecting protected columns; `store::Record` never holds them. The filters stay as a second line. | no | Rule 5 by construction, where a filter was only a convention. |
| C6 | `RecordChanged` omits encrypted fields as well as server-only ones; `RecordWrite.server_only` becomes `withheld`, plus `written_protected`, listed in `changedFields` unconditionally. | events | R7. Consumers re-read; the realtime check already answers `Undecidable` for an absent field (D9). |
| C7 | Protection is immutable from creation. Plaintext-to-encrypted conversion is not built. | yes | p2/05 counted 0 `ENCRYPTED` fields in production, and spike g found the old type stored cleartext. 31 is not built. The copy leaves plaintext in the old column until the field is deleted, and in backups and old events after that. |
| C8 | `pii` has no enforcement yet. | yes | Its consumers are later slices; this spec says so instead of faking one. |
| C9 | `encrypted` and `secret` are refused on the types in R13. | yes | Explicit refusal instead of silent plaintext. Picklists are refused because their dependency rules read stored values, and their domain is public in the schema. |
| C11 | An unreadable value fails per value, in `meta.unavailableFields`, with no error code of its own. | yes | One altered byte must not take down a list page, a record's every edit, or a client in a retry loop. |
| C10 | `immutable` is refused on a protected field. | yes | Resend-equal needs a comparison, an oracle for an editor without READ (24 boundary 1). |

`immutable`, `unique`, `default` and `displayField` on a plain field are unchanged.

## 4. Not ported, and legacy formats

Both formats are inputs to a migration, not storage formats of Kelta Next. A Next record column
never holds them.

| Format | Key | Next reader | Who calls it |
|---|---|---|---|
| `enc:v1:<b64 iv>:<b64 ct‖tag>`; AES-256-GCM, 12-byte IV, no AAD; Java's lenient Base64 (missing padding) | The raw decoded 32 bytes of the reference's `KELTA_ENCRYPTION_KEY`, carried byte for byte (spike g §4) | `core_protection::legacy::open_enc_v1(&RawKey, &str)` | Vault (Phase 3) and `kn-migrate-from-kelta` (Phase 7). No Phase 2 caller; vector tests only. |
| `BYTEA iv(12)‖ct‖tag`; key = HMAC-SHA256(master, tenant id UTF-8) | The reference's `kelta.encryption.master-key` (any length), plus the **original** tenant identifier, never a renamed slug | `core_protection::legacy::open_tenant_field(&[u8], &str, &[u8])` | Nobody: dormant, no row holds it (spike g #2). Kept proven against its vectors. |

**Legacy key mapping.** The caller names one key: the current ring entry, or one previous entry by
key id. There is no trial decryption across keys. Raw use of a master key is decrypt-only, and
ends with Phase 7. The frozen vectors move to kn-core's tests unchanged, and a test checks each
file's SHA-256:

| File | SHA-256 |
|---|---|
| `spikes/g-crypto-compat/vectors/encryption_service.json` | `e8f1a0aceb26deb358876d9c63697eb6374d3d07ef67d529cb31f0682329e1ed` |
| `spikes/g-crypto-compat/vectors/field_encryption.json` | `50b68847ffad3664a39fbb1e99eccaa96d3d3dc133130a28f80cd1137d212969` |

No production database or deployed protected-field round trip has been inspected. The old
`ENCRYPTED` type held cleartext (spike g #2 and finding 4) and has 0 fields, so the Phase 7 mover
has nothing to convert.

| Not ported | Why | Evidence |
|---|---|---|
| Random key fallback | C2 | `FieldEncryptionService` |
| The `ENCRYPTED` field type | C1 | p2/05: 0 fields |

## 5. Decisions and open questions

**Decided by Craig, 2026-11-06.**

1. **Q1.** `secret` implies server-only, with no public override (R10).
2. **Q2.** Content filters, sorts and aggregates over encrypted storage are refused until a
   separate index design is approved (R8).
3. **Q3.** The new envelope uses its own HKDF domain of `KELTA_ENCRYPTION_KEY`, as p2/17 does; the
   raw key serves legacy reads only (Annex A, §4).

**Design calls this spec makes** (Q3's "still to confirm"; recommendations, approved with this
spec): the envelope and AAD (Annex A); a key id as an HKDF fingerprint; per-tenant key derivation;
the read-before-write ring and `kn protection rewrap` (Annex C); legacy readers outside the
record path (§4); protection fixed at creation (C7); `secret` also implies `encrypted`, because a
value nobody may read should not sit in cleartext in the database.

**Open for Craig.**

4. **Q4. Tenant `secret` fields: write-only or dropped?** (C4, R11) *Recommendation: write-only.*
   p1/03 R5 drops a caller's value on a server-only field. That is right for a package field with
   a platform writer. A tenant field has no such writer, so dropping means `201`, value lost, and a
   field that can never hold anything. Write-only makes the attribute useful: a tenant stores a
   token now, and a Phase 3 flow or module reads it through its own reviewed capability. Its cost
   is the one change to R8's "retain the contract", and no reader exists until Phase 3. The
   alternative is to refuse `secret` on tenant fields until that reader exists, leaving `pii` and
   `sensitive` as the only tenant classes in Phase 2.

## 6. Test map

Black-box cases are drafts under `forSlice('p2/21')`: they typecheck and list, and have not run.
The rest are internal tests the implementer writes; `core-protection` is the new crate.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `field-protection.spec.ts › an encrypted field keeps its logical type and offers no query operators` | `acceptance/api` |
| R2 | `› every encryptable type reads back as its plain twin does`, `› null, omitted and empty stay distinct`, `› a currency and its companion read back as a plain currency does` | `acceptance/api` |
| R2 | `core_protection::codec::tests::vectors`, `::refuses_wrong_length_and_trailing_bytes` | kn-core unit |
| R3, R18, C3 | `core_protection::envelope::tests::frozen_vectors` (14 positive, 17 negative of `specs/p2/fixtures/21-field-envelope-v1-vectors.json`), `::nonces_are_fresh`, `::key_domains_differ_from_identity` | kn-core unit |
| R3, C11 | `core_query::it::an_unreadable_value_is_left_out_and_named_in_meta` (altered tag, altered `kid`, unknown `kid`, on get, list, include and a write response), `::one_unreadable_row_does_not_fail_the_page`, `::a_write_overwrites_an_unreadable_value`, `::a_failed_seal_commits_nothing` | kn-core integration |
| R18 | `core_query::it::a_ciphertext_copied_to_another_record_field_or_tenant_does_not_open` (SQL copy between slots and tenants) | kn-core integration |
| R3 | `core_query::it::the_table_and_outbox_rows_hold_no_plaintext` | kn-core integration |
| R4 | `core_protection::legacy::tests::enc_v1_vectors` (positives, `java_lenient_inputs`, `invalid`), `::tenant_field_vectors` (both master lengths, Unicode, empty, wrong tenant, tamper), `::diagnostics_hold_no_key_or_plaintext`, `::vector_files_match_their_sha256` | kn-core unit |
| R4 | `field-protection.spec.ts › a value shaped like a legacy ciphertext is stored as plain input` | `acceptance/api` |
| R5, R17 | `core_protection::tests::secret_has_no_serialize` (compile-fail), `::debug_and_errors_hold_no_sentinel`; `core_metadata::store::tests::a_read_never_selects_a_protected_column`; `core_metadata::pipeline::tests::a_store_error_never_names_a_value`; `kn_core::it::log_capture_holds_no_sentinel` | kn-core unit, integration |
| R6 | `field-protection.spec.ts › a secret is accepted and never served on any record read`; `acceptance/authz` `field-protection.spec.ts › a caller without READ gets no encrypted value from a write response`; `core_api::records::it::a_row_scoped_reader_gets_no_encrypted_value_from_a_write_response`; `core_query::it::included_resources_project_protected_fields`; `core_metadata::history::tests::a_snapshot_is_projected_at_read`, `::diff_of_a_now_server_only_field_is_empty`; `kn_core::realtime::it::a_protected_field_never_reaches_a_socket` | `acceptance/api`, kn-core |
| R7, C6 | `field-protection-events.spec.ts › no event carries a protected value, and an update of only protected fields names them` | `acceptance/platform` |
| R7 | `core_metadata::pipeline::tests::hooks_and_clones_never_see_a_protected_value`, `::a_body_naming_a_protected_field_is_internal`, `::a_protected_only_update_emits_one_event`, `core_outbox::tests::withheld_fields_leave_every_image` | kn-core unit |
| R7, R11 | `field-protection.spec.ts › every resend of a secret counts as a write, so an update is no equality oracle` | `acceptance/api` |
| R8 | `› an encrypted field answers sparse reads and refuses every query over its content`, `› queries treat a secret as an unknown field` | `acceptance/api` |
| R8 | `core_query::grammar::tests::a_row_condition_on_a_protected_field_is_refused`, `core_query::get::tests::a_protected_display_field_is_no_lookup` | kn-core unit |
| R9, C7 | `› encryption and the secret class are fixed at creation`, `› pii and sensitive can change after creation and show in the definition` | `acceptance/api` |
| R10 | `› a tenant cannot set serverOnly, so a secret has no public override`, `› a field definition refuses an unencrypted secret`; `core_metadata::checks::tests::package_secret_is_refused` | `acceptance/api`, kn-core unit |
| R11, C4 | `› a secret is marked write-only in the definition and has no default or example`; `core_metadata::pipeline::tests::a_package_server_only_value_is_still_dropped` | `acceptance/api`, kn-core unit |
| R12 | `› a secret must be supplied on create and survives an unrelated edit`; `core_query::it::an_omitted_secret_keeps_its_ciphertext_bytes`; `core_metadata::history::tests::revert_writes_no_protected_field` | `acceptance/api`, kn-core |
| R13, C9, C10 | `› a field definition refuses …` (14 cases), `› a reference field cannot be encrypted`, `› a protected field cannot become the display field or join a unique constraint`, `› a later edit cannot add what a protected field refuses`; `core_metadata::fields::tests::custom_type_of_a_refused_storage_is_refused` (`uuid`, `many`, a `uuid` companion), `core_metadata::define::tests::the_wizard_refuses_a_protected_display_field` | `acceptance/api`, kn-core unit |
| R14 | `core_metadata::checks::tests::encrypted_on_a_system_collection_is_refused`; `core_storage::plan::tests::a_companion_of_an_encrypted_field_is_bytea`; `› an encrypted field answers sparse reads …` (companion filter) | kn-core unit, `acceptance/api` |
| R15, C8 | `› a field definition refuses a searchable sensitive field`, `› pii and sensitive can change …` | `acceptance/api` |
| R16 | `› a formula cannot read a secret, directly or through another formula`; `core_metadata::formulas::tests::a_transitive_secret_dependency_is_refused`, `core_query::it::a_formula_reads_an_encrypted_input`, `core_api::formulas::tests::a_failed_open_suppresses_a_dependent_formula_and_merges_meta` | `acceptance/api`, kn-core |
| R17 | `kn_core::config::tests::previous_keys_parse_and_refuse` (malformed, duplicate, equal to current, over the limit: exit `78`, value not printed); `kn::tests::protection_commands_are_declared` | kn-core, kn-dev |
| R19 | `kn_core::protection::it::rewrap_reseals_without_touching_updated_at_events_or_versions`, `::rewrap_resumes_after_a_crash`, `::a_rerun_takes_a_row_locked_during_rewrap`, `::rewrap_ends_with_an_unlocked_count`, `::rewrap_passes_rows_it_cannot_open_and_reports_them`, `::rewrap_covers_inactive_fields_and_companions`, `::status_exits_1_while_a_row_is_on_an_old_key`, `::a_ring_entry_reads_while_current_writes` | kn-core integration |
| All | Gate: exact-source candidate on both topologies, twice fresh, with the secret scan on a stack holding protected values | kn-dev gate (p2/39) |

## 7. Contracts touched

Draft fragments: [`fixtures/21-field-protection-contract.schema.json`](fixtures/21-field-protection-contract.schema.json).
They land in kn-protocol first (rule 9), before any kn-core change:

- `schemas/metadata/package.v1`, `collection-definition.v1`, `collection-schema.v1`,
  `collection-type-schema.v1`; `schemas/config/types/fields.v1`: `encrypted`, `classification`,
  `writeOnly`, `x-kn-encrypted`, `x-kn-classification`.
- `schemas/events/record-changed.v1`: `data` and `previousData` leave out protected fields.
- Record resources: optional `meta.unavailableFields`.
- `schemas/metadata/protection-status-line.v1` (new).
- `openapi/core/records.yaml`: the resource `meta` member.

Envelope: [`fixtures/21-field-envelope-v1-vectors.json`](fixtures/21-field-envelope-v1-vectors.json),
frozen. Generated with Node's crypto and independently opened with Python `cryptography` 41.0.7
and a hand-composed HKDF: all 14 positives matched, all 17 negatives refused. Synthetic values
pin the encoding only; they prove neither nonce freshness nor the aws-lc-rs integration.

No new route. `kn-db` adds `ColumnType::Bytea` to its closed list.

**Later slices.** 25: an owner field is a reference, already refused. 29: a view binds only served
attributes. 30: user history inherits R6 and R7, and `trackHistory` stays refused on a protected
field until 30 says how a sealed history reads. 32: search reads `classification` and
`encrypted`, and removes indexed content when a field becomes `sensitive`. 36: a bundle's seed
records leave out protected fields.

## 8. Docs to update

kn-core `CLAUDE.md` package map (`core-protection`), `docs/field-types.md`, `docs/query.md`,
`docs/errors.md`, `docs/events.md`, `docs/schema.md`, a new `docs/runbooks/field-keys.md` (Annex C);
kn-dev `CLAUDE.md` (`KELTA_ENCRYPTION_KEY_PREVIOUS`, `kn protection`); p1/03 R5 and p1/07
§Attributes for tenant secrets; p1/05 R5–R7 for withheld fields; inventory rows and this status
line at build. SDK: a `writeOnly` field is in the input type and not in the read type. Shell: a
secret control is a password-style input, always blank, with "leave blank to keep".

## Annex A — Envelope, codec, type matrix

**Key derivation** (HKDF-SHA256, IKM the decoded 32-byte master):

| Output | Salt (UTF-8) | Info | Length |
|---|---|---|---|
| Tenant field key | `kn-core/field-protection/v1` | `aes-256-gcm` ‖ `00` ‖ tenant UUID (16 bytes) | 32 |
| Key id (`kid`) | `kn-core/field-protection/key-id/v1` | `key-id` | 8 |

Domain table of `KELTA_ENCRYPTION_KEY`: these two, identity's `kn-identity/delivery-intent/v1`
(p2/17), and raw legacy reads. HKDF places the master in HMAC's message; the legacy tenant key
places it in HMAC's key; raw AES is decrypt-only. A new domain is added here.

Per-tenant keys bound the random-nonce budget per tenant: at most 2³² seals per tenant per
master (NIST SP 800-38D), far above any write volume here; rotation renews it. The key id is a
PRF output of a 256-bit secret, so it is safe to store; nothing assigns it, and it cannot be
mislabelled.

**Envelope** (a `bytea` column; the column gives the length, so no length field):

```
offset  size  field
0       2     ASCII "KF"
2       1     version = 1
3       8     kid
11      12    nonce
23      n     ciphertext, n ≥ 0
23+n    16    tag
```

Parsing refuses a length under 39 or over 16 MiB, another magic or version, then a `kid` outside
the ring, before any AEAD call; each is R3's per-value failure. SQL `NULL` is the value `null`; every other value has an envelope.

**AAD** (exact concatenation, no padding):

```
ASCII "KN-FIELD" ‖ 00
u8(1)                              envelope version
kid(8)
tenantUUID(16) ‖ collectionUUID(16) ‖ recordUUID(16) ‖ fieldUUID(16)
u8(part length) ‖ part UTF-8       empty, or the companion suffix (≤ 63 bytes)
u8(1)                              codec version
u8(storage tag)
```

The tenant comes from the `TenantTx`; collection and field ids from the resolved definition
(`Collection` and `Field` gain their row ids, filled from `UserCollection.id` and `UserField.id`); the record id exists before the store step (`store::insert`,
ids are server UUIDv7). Field and collection names are absent, so a rename cannot invalidate a
value. A recreated field has a new id and a new column.

**Plaintext codec v1**, applied to the coerced value after `StorageType::normalize`, so a read
equals a plain field's form. Fixed widths keep `boolean` and integer lengths from leaking.

| Tag | Storage | Bytes |
|---|---|---|
| 1 | `string` | UTF-8 |
| 2 | `text` | UTF-8 |
| 3 | `integer` | 8 bytes, big-endian two's complement |
| 4 | `float` | IEEE 754 binary64, big-endian, finite |
| 5 | `boolean` | one byte, 0 or 1 |
| 6 | `decimal` | ASCII of the normalized text |
| 7 | `date` | ASCII `YYYY-MM-DD` |
| 8 | `datetime` | ASCII of the normalized text, rounded to microseconds |
| 9 | `json` | UTF-8 JSON text of the coerced value |

A decode that does not consume exactly the payload is R3's per-value failure.

**Type matrix** (the core catalog; R13 decides a tenant `CUSTOM_` type by storage, config,
companions and flags):

| Field type | `encrypted` | Why refused |
|---|---|---|
| `STRING`, `TEXT`, `RICH_TEXT`, `PHONE`, `EMAIL`, `URL` | yes | |
| `INTEGER`, `LONG`, `DOUBLE`, `BOOLEAN`, `DATE`, `DATETIME` | yes | |
| `CURRENCY` (with companion), `PERCENT` | yes | |
| `JSON`, `ARRAY`, `GEOLOCATION` | yes | |
| `FORMULA` | no | computed, nothing stored |
| `LOOKUP`, `MASTER_DETAIL` | no | foreign key, cascade, traversal |
| `EXTERNAL_ID` | no | a unique index needs the value |
| `PICKLIST`, `MULTI_PICKLIST` | no | C9 |

**Physical storage.** `core-storage::plan` gives a protected field and its companions
`ColumnType::Bytea` and no index beyond `NOT NULL` where required. A stale pod cannot store
plaintext: protection is fixed at creation, so a pod either does not know the field yet (the
attribute is unknown) or knows it as protected, and a `bytea` column refuses a typed bind anyway.

**Crate and boundary.** `crates/core-protection` owns the ring, HKDF, envelope, codec and legacy
readers, on aws-lc-rs as kn-identity. Its plaintext types are `Secret`-wrapped and have no
`Serialize`; erasure of memory is best effort (`kn_config::Secret` does not zeroize). Wiring is
explicit in `main()`: `Bootstrap.encryption_key` and the previous keys build one `FieldKeys`
handed to the pipeline and the engine.

## Annex B — Paths

**Write.** Order, for every actor:

1. **Split, at the entry of `Engine::create`/`update`, before `sent = body.clone()`** (`engine.rs:639,661`).
   Each protected field's value moves from the body into a `Secret` map, and an API caller's
   package `serverOnly` value is discarded there, by a new `package_server_only()`; a tenant
   secret is not in that list. Only names stay: the hooks' context gains `protected_supplied`,
   for 24's write admission. The map is a typed argument of `Pipeline::create` and `update`, and
   the pipeline answers `Internal` for a body naming a protected field, so a direct caller fails
   closed. Today's direct callers (cascade, settings, authz, provision, define) carry none.
2. **Stages 1, 1a, 2–5 run on the remaining body.** `UserField::spec()` sets `server_only` from the class. Stage 4 has nothing to do:
   `systemMaintained` is refused on a protected field.
3. **Coerce and check the map beside stages 6–8** with the same `coerce`, `normalize` and
   per-field rules as a plain field (so `"42"` is accepted as for a twin), in place, and with no value
   in any message. `required` is judged here: absent or `null` on create, `null` on update.
   `validate::validate` and the null-fill at create skip protected fields.
4. **`store::insert`/`update` seal and bind them.** The no-change gate (`pipeline.rs:736`) passes
   when the map is non-empty; `written_protected` reaches the outbox (C6).

A delete and a cascade open nothing, so a record with an unreadable value can still be deleted.

**Read.** The only open site is `core_api::formulas::Projection`. `sql.rs` selects the ciphertext
of encrypted fields beside `served_columns`; `engine` returns it as a `Sealed` map beside each
`Record` (no `Serialize`); `Projection` opens, after admission, the attributes it serves and a
formula's dependency closure, on list, get, `include` and write responses alike. A failed open
denies that input in the formula's `can_read` check (R3). A write response
runs one more select of those columns in the transaction, and passes the `Operation::Read` scope
derived the way `records.rs:679` already derives `formula_scope`, now whenever the collection has
encrypted or computed fields. Secret columns are selected by no read. Rewrap (Annex C) reads
ciphertext through its own statement.

| Path | Today | Change |
|---|---|---|
| `GET /api/{collection}`, `/{id}` | `engine.rs` `served`, `sql.rs:85` | Open encrypted after admission; secret never selected |
| Create and update responses | `records.rs:704`, write scope | Open only under a read scope admitting the record (R6) |
| `store::find`, `find_by`, `list`, `insert`/`update`/`delete` `RETURNING` | `row_json` reads every column into `Record` | Protected columns left out (C5) |
| `include`, `include.rs:115` | Filters server-only references | Related records use the same `Projection`, under the related collection's scope |
| `_aggregate`, list grammar | `query_field`, `served_field` | R8 |
| `GET /{id}` by display field | `get::lookup` via `query_field` | Display field cannot be protected (R13) |
| `_history`, `_history/{version}`, `_diff`, `_revert` | Snapshot filtered at write only; config collections only | Project at read (R6); `revert_body` unchanged |
| `RecordChanged`, `core-outbox/src/lib.rs:170` | Strips server-only | `withheld` (C6); the `PlatformFor` branch too |
| Realtime `core-realtime` | Event images, then re-read as subscriber | No change: no image holds them; R8 keeps them out of conditions |
| `/api/collection-definitions[/{name}]`, `collection_schema.rs:239` | Hides system server-only | Tenant secret listed `writeOnly` (R11); package one still hidden |
| Generated schema, `schema.rs:71` | Skips server-only | Secret property `writeOnly`, no default; `x-kn-operators: []` |
| `/api/admin/config/**`, exports, `in_item_form` | Skips server-only values | Field rows carry the two attributes; no record value is exported |
| `POST /api/formula-checks`, `formulas.rs` | Runtime `formula_allowed` | R16 |
| `/api/me/permissions`, `access.rs:407` | Reports user fields | Unchanged: a secret's grant governs writing; its name is not secret |
| `provenance::content_hash`, `graph`, `natural_key`, `unique_taken`, `key_taken` | Config rows | Unreachable: R13, R14 |
| Internal error text, `store.rs:209`, `core-api/src/error.rs:64`, `messages.rs:15` | Can echo a value | `{value}` removed from the first; the others unreachable by R13 |

kn-notify and kn-identity read no record values, and kn-edge none at all: unchanged. A path built
after this slice applies these rules (Phase 2 README → Every read path).

## Annex C — Keys, rotation, rewrap

**Ring.** `KELTA_ENCRYPTION_KEY` seals and opens. `KELTA_ENCRYPTION_KEY_PREVIOUS`, a new optional
kn-core bootstrap value like `KELTA_AUTH_ISSUER_URI`, read by `kn_core::config` and declared in `kn` (comma-separated Base64 of 32 bytes each, at
most 4), only opens. Startup refuses (`78`) a malformed entry, a duplicate, or an entry equal to
the current key. `open` picks by `kid`, never by trial.

**Operator commands** (`kn-core`'s, embedded in `kn` like `outbox dead`; `DATABASE_*`, the keys, no
NATS):

- `kn protection status [--tenant <slug>] [--json]`: per tenant, collection, field and part, rows
  per key id, inactive fields and collections included. Exit `0` when every row is on the current
  key, `1` when not, `78` on bad config. Ids and counts only.
- `kn protection rewrap [--tenant <slug>] [--batch-size <n>]` (default 500): one `TenantTx` per
  batch (rule 4). Walks each column by a keyset cursor (`id > $last ORDER BY id`), taking rows with
  `substring(col from 4 for 8) <> $current` `FOR UPDATE SKIP LOCKED`; opens with the ring, seals with the current key and a fresh nonce, updates that column only:
  `updatedAt`, versions and events stay. Idempotent; a crash resumes at the next batch.
  A row that fails to open is reported by id, left as it is and passed, so bad rows cannot starve
  later ones. `SKIP LOCKED` hides a locked row from the walk, so the command ends with an unlocked
  count of rows off the current key, and exits `1` unless it is zero. A rerun takes what remains. A rewrite through the API repairs a bad row.

**Who holds the key.** Each service reads its own `KELTA_ENCRYPTION_KEY`. `kn-core` uses it for
fields, and kn-identity for sealed delivery intents (p2/17: no ring, quiesce and drain). kn-notify
reads it at bootstrap and uses nothing derived from it; kn-edge does not read it. No value sealed
by one service is opened by another, so **in a split install `kn-core` rotates alone**, and identity
rotates later on its own terms. That needs a value per service: `compose.split.yaml` shares one
anchor, so an install copying it must split it first, or follow step 3. All-in-one `kn` is one
process with one variable, so step 3 applies to it.

**Rotation runbook.**

1. Generate the new key K2 and note its `kid`.
2. Roll K2 into `KELTA_ENCRYPTION_KEY_PREVIOUS` on every `kn-core`. Every pod can now read it.
3. Where identity shares the variable: quiesce producers and drain sealed intents (p2/17), first.
4. Roll `KELTA_ENCRYPTION_KEY=K2`, `KELTA_ENCRYPTION_KEY_PREVIOUS=K1` on every `kn-core`.
5. Run `kn protection status` and check no row shows `known: false`. Run `kn protection rewrap`,
   then `status`, until it exits `0` or only rows that failed to open remain.
6. Remove K1 from the ring. Keep it in cold storage for as long as a backup sealed under it is kept.

A row that fails to open under a key the ring holds is already lost, so it does not hold up step 6:
record its ids. Its owner writes a new value; a `required` field's value that nobody knows needs the
record deleted, or `required` lifted and the value set to `null`.

**A wrong key is quiet by design** (R3 answers `200`): every read loses its values while writes
seal under the wrong `kid`. So the runbook alerts on `kn_field_open_failures_total{reason="unknown-key"}`
above zero, and runs `status` after every key change. Recovery loses nothing: put the right key
back as current and the wrong one in the ring, then rewrap.

Step 2 before step 4 is the read-before-write rule: no pod meets a `kid` it cannot open. Skipping
it costs unavailable values for the roll's duration (R3), never a loss. Compromise of a key is the
same runbook, done at once; old backups stay exposed to the old key.

## Annex D — Review record

Independent adversarial review, a subagent with no sight of the extractor's reasoning, 2026-11-06.

**Round 1: one blocker, seven majors.** Vectors recomputed and the crypto design found sound.

| Finding | Closed by |
|---|---|
| B1 Write responses opened values for a caller without READ | R6, Annex B Read; authz case |
| M1 A protected-only update emits no event | R7, C6, Annex B step 4 |
| M2 Extraction point conflicted with stage order | R5, Annex B steps 1–4; `systemMaintained` refused on all protected fields; tenant secret apart from package `serverOnly` |
| M3 Package `secret` contradicted itself | R10: refused in packages |
| M4 Holes in codec and matrix (`uuid`, `many`) | R13 allow-list by storage |
| M5 Rotation contradicted R19 across services | R19 scoped; Annex C → Who holds the key |
| M6 One bad value's blast radius | R3, C11: per-value failure; both error codes dropped |
| M7 Vacuous or wrong draft tests | Cases rewritten; admin case removed |
| Minors: R2 exactness, rewrap spinning, Annex B guesses | R2; keyset cursor; Annex B names `Projection`, `Sealed`, row ids |

**Round 2: no blocker; all round-1 findings verified closed against the code.** One new major and
four minors, closed here:

| Finding | Closed by |
|---|---|
| N1 A failed open gave a formula a false result | R3, Annex B Read: a denied input; `meta` merged; test added |
| N2 The split was not fail-closed for direct pipeline callers | R5 reworded; Annex B step 1: typed map, `Internal` on a named field |
| N3 "Rotates alone" against the shared compose anchor; quiesce dropped; no cancel path | Annex C: a value per service; quiesce restored; cancel removed |
| N4 Rewrap: hidden locked rows, an unrepairable `required` value | Unlocked count at the end; lost rows do not block step 6 |
| N5 A wrong key is silent | Annex C: alert, `status` after each key change, recovery |

The round 2 fixes were made after that review and have had no third pass.
