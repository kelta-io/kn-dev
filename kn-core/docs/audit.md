# The audit store (kn-dev spec p10/19)

Audit rows are stored by the audit writer (`kn_core::audit_writer`, spec p2/11) and made tamper
evident by the chain in `kn_core::audit_chain`. This page is the operator's and the auditor's guide.

## What is stored

Every `audit_event` (and `platform_audit_event`) row carries `actor_kind` (R1), the install's
`actor_via_module` and `actor_via_kind` (R3, looked up from `tenant_module` by the principal), its
`retention_class` (R22a: `touch` for the touch types, `default` otherwise), and the proof:

- `leaf`: `SHA-256("kn-audit-leaf-v1" 0x00 tenantId id JCS(stable) JCS(commitments))`. `stable` is the
  row's immutable members; personal members (`actorLogin`, `clientIp`, `userAgent`, `targetName`,
  `x-kn-personal` `details` paths) are **committed** with the row's random `salt`, not contained.
  The same code (`kn_audit::leaf`) and the golden vectors
  (`kn-protocol/schemas/events/examples/audit-leaf.golden.json`) serve the writer, the verifier and
  `kn audit verify`.
- `block_no`, `block_pos`: set once, when the sealer seals the row.

## Blocks and the chain

`core.audit.seal` (seeded `audit-seal`, every minute) seals, per tenant and class, the unsealed rows
in `(created_at, id)` order into one block when the oldest is older than `audit.chain.seal-seconds`
or `audit.chain.max-block-rows` are waiting. A block holds the RFC 6962 Merkle root of its leaves,
the previous block's hash (32 zero bytes for block 1, or the anchor's hash after retention) and an
ES256 signature over `block_hash`. It enqueues `audit.block-sealed` (`kelta.event.<tenantId>.audit.block-sealed`,
no row data): a tenant that wants an external write-once copy subscribes (R31).

Signing keys (`audit_signing_key`) are platform rows sealed in the vault envelope with the `kid` in
the binding. Exactly one is `ACTIVE`; `core.audit.rotate-signing-key` rotates one older than
`audit.chain.signing-key-max-age-days` and keeps the old public key. A key that does not open stops
sealing (the job fails); it never signs with another key.

## Append-only by privilege

The application role (and `kn_org_root`, which mirrors it: kn-db's `mirror_app_grants` mirrors
column-level privileges too) holds `SELECT` and `INSERT` on the audit tables and `UPDATE` only on
`audit_event.block_no` and `block_pos`; no `DELETE`, no `TRUNCATE`. A trigger refuses to move a
sealed row's position. Deleting is the SECURITY DEFINER function `audit_retention_delete`;
redaction is `audit_redact`. Tests: `audit_chain::it::update_and_delete_fail_with_42501_and_column_privileges_are_exact`,
kn-db `mirror_does_not_widen_audit_privileges`.

## Retention (R22a, R29)

`core.audit.retention` deletes whole sealed blocks, oldest first, whose newest row is older than the
class's window (`audit.retention.by-class` object `class -> days`, else `audit.retention-days`),
leaves one `audit_chain_anchor` row per chain so the next block's `prev_hash` still resolves, and
lowers `audit_storage_usage`. An unsealed row is never deleted: the sealer seals it first. Dry-run
(`audit.retention.dry-run`) counts only.

## What a verified chain proves (R32)

(a) With these privileges an attacker with only application access cannot change or delete a row, a
leaf or a block. (b) A database writer without the signing key who edits, deletes, inserts or
reorders is detected (`leaf-mismatch`, `count-mismatch`, `root-mismatch`, `missing-block`,
`prev-mismatch`, `bad-signature`, `unknown-key`, `hash-mismatch`, `part-digest` for an export). (c) One with the key can rewrite
the chain from some block on; an external anchor from before that point (`audit.block-sealed`)
detects it. (d) Rows inserted and deleted inside one seal interval are not covered.

## Runbooks

- **Verify offline**: `kn audit verify <export-dir>`; exit 0 verified, 1 failed (names class, block
  and kind), 78 unreadable.
- **A failure kind**: `leaf-mismatch` a stored row differs from its leaf (inspect the row named by
  `rowId`); `count-mismatch`/`root-mismatch` a row was deleted or added in the block;
  `missing-block` a block is gone; `bad-signature`/`unknown-key` a block or key was altered or
  removed; restore from the last good backup and the external anchors.
- **Redact a user's personal members**: `kn audit redact --tenant <slug> --user <id> [--login <login>]`.
  Leaves every leaf and block valid.

## Verify and export online (R27, R34, R36)

All routes are `root-only`, need `VIEW_AUDIT`, and the verification and export routes need a
signed-in session (`403 AUDIT_NEEDS_SESSION` otherwise) and are never an agent's act.

- `POST /api/audit-verifications` (`class`, `fromBlock`, `toBlock`, `sampleRows`) answers `201`
  `PENDING`; the queue job `core.audit.verify` (`audit_chain/verify_job.rs`) walks the chain with
  the same `kn_audit::verify::Walker` as `kn audit verify` and moves the row to `OK` or `FAILED`
  (`firstFailure`), writing `audit-verification.completed`. `audit.verify.max-concurrent` runs at
  once (`409 AUDIT_VERIFICATION_BUSY`). `sampleRows` is accepted and bounded by
  `audit.verify.max-sample-rows`; a run always recomputes every row's leaf of the range.
- `POST /api/audit-exports` (`class` default `default`, `from`, `to`, `format`) answers `201`
  `PENDING`; the queue job `core.audit.export` (`audit_chain/export.rs`) writes the bundle as
  `audit_export_part` rows in one transaction: part 1 `manifest.json`, then `blocks-1.ndjson.gz`,
  `events-<k>.ndjson.gz` and a last `README.txt`. The requester alone reads `GET
  /api/audit-exports/{id}`, `GET .../parts/{n}` (audited `audit-export.downloaded`) and `DELETE`
  (audited `audit-export.erased`); the sweep of `core.audit.retention` erases exports past
  `audit.export.keep-days` (`expired`). A range over `audit.export.max-rows` is `409
  EXPORT_TOO_LARGE`; a bundle past `audit.export.max-bytes` ends `FAILED` `EXPORT_TOO_LARGE`.
- `GET /api/audit-signing-keys`: the public JWKs; the private half has no `Serialize`.

Run the downloaded parts through `kn audit verify <dir>` after saving them under their names.

## Recording: tenant types and `POST /api/audit-records` (R16-R19)

A tenant defines its own audit types as rows of `audit_custom_type` through `/api/audit-custom-types`
(`CUSTOMIZE_APPLICATION`): `custom.<segment>(.<segment>)*`, a `category` (`custom` or `touch`), a
`severity`, a `retentionClass` and a `detailsSchema` (a draft 2020-12 subset: no `$ref`, no
`x-kn-personal`). A type never joins the static `kn_audit` catalog (rule 3): a `custom.*` name resolves to
the template entry `kn_audit::catalog::CUSTOM`, and the audit writer reads the tenant's row by
`(tenant, name)` in the transaction that stores the event, for its category, severity and chain class. A
type with rows cannot be deleted (`409 IN_USE`). `POST /api/audit-records` (`WRITE_AUDIT`) writes one row
as the caller (never named in the body), checks `details` against the type's schema and
`audit.record.max-skew-seconds`, and answers `201` with `Cache-Control: no-store`. The flow tool
`audit.record` does the same as the run's actor, in the step's transaction.

## Touch (R10-R14)

A record write is a touch when the writer's profile (`touchMode` `writes` or `reads-and-writes`, at the bound
node) says so, or when `audit.touch.ancestor-actor` is `true` and the record's node is strictly below the
writer's bound node. `core_metadata::touch::Touch` is an every-collection effect hook (and delete guard) that
enqueues `touch.record-written` through `kn_audit::enqueue` in the write's own transaction: it commits or
rolls back with the write, and a closed lane refuses the write. The event names ids and field names only. An
approval decision by a marked profile, or on a step with `touch: true`, writes `touch.flow-step` with
`reasonPresent`, never the comment.

## Metrics

`kn_audit_blocks_total{class}`, `kn_audit_seal_failures_total{reason}`, `kn_audit_seal_seconds`,
`kn_audit_chain_failures_total{kind}` and `kn_audit_redactions_total` (`audit_chain::metrics`).

## Not built yet

Read touches (`touch.record-read`, R12: `audit_touch_window` exists, no read path emits yet), the
`kn-core.audit` native port (R16), the platform chain's `/{slug}/api/admin/audit-*` routes and export (R40;
`audit_chain::platform` seals and verifies it), the `ERASURE` write source and `erasureDeleteAllowed` (they
belong to p10/08, which is not built), and a record's trail's record-read check (R20): see spec p10/19,
Implementation outcomes.
