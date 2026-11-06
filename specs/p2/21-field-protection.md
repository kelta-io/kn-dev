# P2.21 — Field protection

> **Status:** Draft extraction; not approved, implemented or runtime-certified. Merged as a draft at Craig's request on 2026-11-06: not approved, do not implement from it.
> **Repos:** kn-core, kn-protocol; SDK types/consumers where the reviewed protection contract requires them.
> **Extractor:** root, 2026-11-03. This session read reference Java; a distinct session must implement this slice.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.
> **Compatibility vectors:** spike g pins `ef88109646df22b979fea913a0791732a4f6e0df`; the historical spike PASS is not an implementation or deployed result for this slice.

## 1. Scope

Inventory rows `core.authz.field-encryption` and `core.authz.server-only-fields` and the
classification requirement assigned to21. The inventory's reference-complete status does
not describe Next implementation. Depends on05's field type/codecs and the existing write,
query, history and config/schema pipelines. This is a security slice requiring explicit
spec review and an independent implementer.

Encryption is a field attribute over its logical type: an encrypted phone remains a phone,
not a new `ENCRYPTED` field type. Server-only handling is independent of encryption: encrypted
public business data can be served to an authorized reader, while a server-only value must
never be serialized to a public response. Classification (`pii`, `sensitive`, `secret`) adds
metadata and its first enforcement uses; it is not field-level Cedar grants (24), masking
(later), owner scope (25), or the full credentials vault (Phase 3).

## 2. Required behavior

| # | Rule | Evidence / Next boundary |
|---|---|---|
| R1 | Declare encryption and classification on the field while retaining its logical type, validation, schema and typed value semantics. Do not revive the refused ENCRYPTED field type or limit the implementation silently to strings. | Phase 2 plan21; approved05. |
| R2 | Validate the logical plaintext through the existing pipeline, encrypt before durable storage, and decrypt only through an explicit protected internal boundary. Preserve exact decimals, temporal values, JSON values, null, omission and empty strings without float/string coercion. | Existing typed codecs and write pipeline; proposed storage integration below. |
| R3 | Authenticated encryption uses AES-256-GCM, fresh cryptographically secure 12-byte nonces and 128-bit tags. No deterministic/fixed nonce, plaintext fallback, random startup key fallback or unauthenticated decrypt success. A wrong key, altered tag or malformed envelope fails closed without returning a value. | EncryptionService and FieldEncryptionService; spike g vectors. |
| R4 | Existing persisted `enc:v1` values remain decryptable using their original key/format semantics. The separate tenant-derived BYTEA format remains explicitly identified and compatibility-tested. A failure parsing/authenticating a new envelope must never trigger a permissive fallback to another format. | Frozen spike g vectors and format inventory. |
| R5 | Server-only material is held in a `Secret<T>` type without Serialize. Public DTOs, errors, Debug/Display, tracing, events, history, diffs, schema examples/defaults and config exports cannot accidentally serialize it. Explicit internal exposure must be narrow, purpose-bound and independent of browser projection. | CLAUDE critical rule5; inventory server-only row. |
| R6 | Apply the same current server-only projection to list/detail/create/update responses, sparse fieldsets, included resources, record/history/diff/revert views, config items, generated editors and realtime payloads. Becoming server-only must protect older snapshots as well as future writes. | Existing p1 server-only behavior;19 consumes history;02 realtime. |
| R7 | Public filters, sorting, aggregation, search, computed/formula output and reference labels cannot turn a protected field into an indirect read oracle. Refuse unsupported protected operations explicitly; do not silently filter after pagination or report a fabricated empty result. | Existing query grammar treats server-only names as unavailable;16 formula projection;32 search must consume classification. |
| R8 | Server-only client-write behavior and system-maintained/immutable rules retain the existing pipeline contract unless this spec records an approved deliberate change. An omitted secret on an unrelated edit preserves it; historical revert cannot overwrite a protected value by resubmitting a redacted snapshot. | p1 metadata rules; current FieldSpec and history filtering. |
| R9 | Classification is schema-visible metadata with validated values. `secret` is server-only by default. Search indexing excludes protected/classified values according to the reviewed32 contract; migrations must remove already-indexed forbidden content before claiming protection. | Phase 2 plan21 and32. |
| R10 | Keys are credentials supplied through an approved startup/secret boundary, never tenant/profile settings, public schema content or config-tree exports. Invalid or missing required keys refuse protected operations; key bytes and decrypted data never enter diagnostic/error text. | CLAUDE critical rule5; reference key validation. |
| R11 | Encryption/protection changes cannot merely relabel existing plaintext as encrypted or leave old plaintext in history, indexes or event payloads. Definition changes, backfill/re-encryption, cache invalidation and failure recovery need a reviewed atomic/versioned transition plan. |31 owns schema migration/apply; current05 storage immutability constraints. |
| R12 | Enforce tenant/collection/record/field binding for new protected storage according to the reviewed envelope contract. Wrong-context copies, cross-tenant requests and forged browser metadata cannot reveal or mutate another protected value. Document legacy formats' absence of this binding honestly. |14 tenant admission; new envelope review below. |

## 3. Deliberate changes and exclusions

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Field protection is metadata over the original field type; no ENCRYPTED type. | yes | Accepted Phase 2 plan/05 re-decision. |
| C2 | Do not copy FieldEncryptionService's random key fallback when its master key is absent. | operator | An ephemeral key can make persisted data unreadable after restart. |
| C3 | New ciphertexts should use an explicitly versioned, context-bound envelope; preserve exact legacy readers separately. | storage/operator | Prevent ambiguous format detection and make future key rotation reviewable. Proposed, not yet approved. |
| C4 | Classification is consumed by real exposure/search paths; a decorative schema flag alone is insufficient. | yes | Explicit plan21 requirement. |

Masking, per-profile field grants, owner predicates, a full vault, automatic external KMS
provisioning and blind indexes are not silently added here. If an encryption requirement
needs one of those mechanisms, resolve the dependency before approving the slice.

## 4. Compatibility evidence

| Format | Original behavior | Required Next proof |
|---|---|---|
| `enc:v1:<iv>:<ciphertext>` | EncryptionService: standard Base64 IV and ciphertext+tag; AES-256-GCM; exactly 32-byte Base64 master key; 12-byte IV; no AAD, tenant derivation or key id. Used by credentials and other persisted secrets listed in spike g. | Decrypt every synthetic positive in `spikes/g-crypto-compat/vectors/encryption_service.json`; retain its malformed/wrong-key/tamper negatives. Do not reinterpret as the tenant-derived field format. |
| Tenant-derived BYTEA | FieldEncryptionService: `iv(12) || ciphertext || tag`; key = HMAC-SHA256(master, original tenant identifier UTF-8); no AAD. Spike g identifies the reference wiring as dormant, not a populated encrypted user-field deployment. | Decrypt `vectors/field_encryption.json`, including Unicode/empty values and both master-key lengths; wrong tenant/key/tamper refuse. Never substitute a renamed tenant slug for the original derivation identity. |

These are source/vector requirements. No current production database, deployed protected-field
round trip or Next storage migration has been inspected by this extraction. Do not regenerate
or rewrite the frozen vectors to make a new codec pass. Reference `EncryptionService.java`,
`FieldEncryptionService.java`, `CredentialEncryptionHook.java`, and spike g `RESULT.md`.

## 5. Proposed technical contract — review required

The field descriptor should expose encryption/classification capabilities without exposing
key material. Logical value schemas remain05's schemas; the storage adapter owns encrypted
physical representation. Specify legal combinations for every currently supported storage
kind, including JSON and relationship/computed fields. Any unsupported combination must be
explicitly reviewed, refused at definition save, and reflected in generated schemas/forms;
no fallback to ordinary plaintext storage is allowed.

Recommend a versioned envelope for new writes with an opaque key id and explicit typed-codec
version. Authenticate immutable tenant, collection, record and field identity plus envelope
version/key id as AAD (or an equivalently reviewed domain binding). Stable identities must
survive renames. New-record identity must exist before encryption. The exact binary layout,
AAD encoding, key derivation, key-ring lifecycle and maximum lengths need protocol/security
review and frozen vectors before implementation. Do not invent a local crypto format in a
service helper. Legacy readers retain their exact original semantics and their weaker context
binding must not be advertised as equivalent protection.

Use the established lossless logical type codec before encryption and after successful
authentication; JSON-string conversion is not a substitute for a typed codec. A string that
looks like `enc:v1:...` received as an ordinary field value is plaintext input to the declared
logical type, not authority to install caller-supplied ciphertext or skip encryption.

Keep ciphertext and plaintext secret wrappers out of generic `serde_json::Value` records
until a caller-authorized, non-server-only response projection explicitly produces a public
value. Inventory all current read/write/hook/event paths before claiming type-level coverage.
Existing omission filters are useful defenses, not proof that Secret<T> prevents serialization.
A privileged setup page, platform principal or internal bearer is not a universal secret-read
permission. Server-only values are never made public by changing a browser fieldset.

Definition changes need a migration decision: how a nonempty plaintext column becomes
protected, how old history is treated, how encryption is removed, how a renamed field keeps
its AAD identity, and how old keys remain readable during rotation.31 is not implemented and
cannot be assumed as an available migration engine. Do not enable a schema toggle on populated
data until this transition contract is implemented and tested.

## 6. Product/security decisions still to resolve

Not ready for approval until the technical contract above and the test matrix below are
completed against current Next source. Do not implement these recommendations implicitly.

1. **Secret classification override:** recommend making `secret` imply server-only, refusing an
   explicit public override. The plan currently says "by default"; a strict implication is a
   policy choice that needs review. An alternative requires an explicit, independently enforced
   declassification policy and tests, not an unchecked `serverOnly: false`.
2. **Encrypted query capabilities:** recommend refusing content filters/sorts/aggregates over
   encrypted storage until a separate approved index/search design exists. Confirm required
   business-query behavior and every supported type combination before approval.
3. **Key/envelope lifecycle:** the master key is settled: `KELTA_ENCRYPTION_KEY` (p1/01). The new
   envelope uses its own HKDF domain, as p2/17 does; the raw key serves legacy reads only. Review
   that shared use. Still to confirm the new-write envelope, key ids,
   legacy key mapping and rotation/backfill behavior. Existing key formats must remain readable;
   do not label a new binding scheme as legacy-compatible encryption without the legacy reader.

## 7. Acceptance matrix — planned, not run

| Named case / owning layer | Assertions | Rules |
|---|---|---|
| `legacy_envelope_vectors` / native crypto + Linux CI | All original enc:v1 positives/negatives; no key or plaintext in failure diagnostics. | R3, R4, R10 |
| `legacy_tenant_field_vectors` / native crypto | Both master-key lengths, original tenant identifier, empty/Unicode; cross-tenant and changed tag fail. | R3, R4, R12 |
| `typed_encrypted_field_roundtrip` / Core + API | Every approved storage-kind combination preserves typed values, exact decimals, temporal/JSON/null/omitted/empty distinctions; phone remains phone; ENCRYPTED remains refused. | R1, R2, C1 |
| `new_envelope_context_binding` / native + storage integration | Fresh nonces; wrong tenant/collection/record/field/key id and altered header/tag refuse; no fallback between formats. | R3, R4, R12, C3 |
| `secret_no_serialize` / compile-fail + native | Secret<T> has no Serialize; Debug/Display/errors/log capture omit sentinel bytes. Explicit protected exposure is tested at its actual authorized caller. | R5, R10 |
| `server_only_all_projections` / API + realtime | Sentinel absent from every R6 path, included resources, history/diff and generated config schemas; sparse/query operations cannot expose it. | R5–R7 |
| `newly_server_only_old_history` / controlled migration + API | Old values, changedFields, diff labels and previous realtime/index content cannot leak after the change. Missing/null remain distinct. | R6, R9, R11 |
| `protected_write_preservation` / Core + API | Existing client-write contract, omitted secret preservation, immutable/system guards, unrelated updates and redacted revert; no phantom history version on refusal. | R2, R8 |
| `classification_enforcement` / schema + API + search integration | Validated classifications, approved secret-default/override rule, no unsafe schema defaults/examples,32 exclusion and removal of old indexed material. | R5, R9, C4 |
| `protection_definition_races` / Core barriers | Concurrent write/schema/protection/key rotation cannot store plaintext under a protected descriptor or publish stale protection metadata. Failed transitions roll back safely. | R10–R12 |
| `protected_candidate_gate` / both topologies | Exact-source distribution includes actual protected storage and legacy-fixture round trips; twice fresh per topology with normal scan/cleanup evidence. | All |

No new executable acceptance case is claimed by this draft: field attributes, envelope and
migration contracts must be settled before tests assert a proposed API shape. Each rule and
visible change needs a real Next test or a named internal test before approval. Existing
source filtering tests or the historical spike PASS cannot certify all-path protection.

## 8. Current Next gaps and documentation

At Core `36e6a72` (the p2-b9 cohort), FieldSpec has `server_only` and query,
resource, schema, history and provenance paths contain omission checks. No encryption or
classification descriptor is present in that inspected FieldSpec. Query grammar already
refuses server-only filter/sort/sparse-field access. These observations establish reuse
points, not complete21 enforcement or a Secret<T> audit. In particular, old-history projection,
realtime, config exports, formula dependencies, internal consumers and serialization must be
reviewed together.

Update protocol schemas/OpenAPI, field-type capability documentation, config/schema forms,
operator key/rotation guidance, crypto vector ownership, migration guidance and inventory Next
test mappings. Obtain the required security/spec review before a distinct session implements
this slice. Whole Phase 2 completion still requires the full cumulative twice-fresh gate on
both deployment topologies; this draft is not release evidence.
