# P10.19 — The audit store and the touch SDK: tamper-evident audit, actor kinds, one way to record and read

> **Status:** ✅ Built (2026-12-16, fifth piece): everything of the fourth piece, plus read touches with coalescing windows (R12), the `kn-core.audit` port and its module client (R16), a record's trail with its record-read check (R20), and the platform chain's `/{slug}/api/admin/audit-*` routes and export (R40). The audit redaction for an anonymized user (p10/08 R46) and the `ERASURE` write source are p10/08's, built there. Draft of 2026-12-15. Security slice: it changes the audit writer, the audit table's
> privileges, the audit event contract and what is signed, and adds a signing key. Craig reviews
> the spec; the reviewer bot reviews it too.
> **Repos:** kn-core (`kn-core` `audit_writer`, `core-jobs`, `core-metadata`, `core-authz`),
> kn-sdk-rust (`kn-audit`, `kn-module`), kn-protocol, kn-identity, kn-edge, kn-notify, kn-files
> (producers: the `actor.kind` member), kn (the `audit` commands), kn-dev (acceptance, inventory) ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature: today's Kelta has an audit log with no tamper evidence, no
> actor kind and no way for a tenant's own application to add to it. Kelta Next was read at
> `origin/main` `2112f4cbd`: kn-sdk-rust `crates/kn-audit/src/{lib,event,digest,catalog,queue,pending}.rs`,
> kn-core `crates/kn-core/src/audit_writer.rs`, `crates/kn-core/migrations/0021_security_audit.sql`,
> `crates/core-jobs/src/retention/audit.rs`, `metadata/system/collections/audit-events.json`,
> kn-protocol `schemas/events/audit-event.v1.schema.json`, `event-types.v1.yaml`,
> `schemas/internal/kn-assertion.v1.schema.json`, `docs/events.md` → Audit, and specs p2/11 (audit
> log), p5/01 (delegated tokens), p5/14 (kn-mcp), p9/06 R56 (actor node), p9/12 R32 (export parts).

"Spec pN/NN" names another slice and its terms are used as defined there. This spec **extends** p2/11:
the outbox, the `KN_AUDIT` work queue, the pending queue and receipts, the coalescing windows, the
capacity lanes and the `event-types` catalog stay exactly as they are. In this spec:

- **audit row**: a row of `audit_event` (tenant) or `platform_audit_event` (platform).
- **actor kind**: *how* an actor acted (R1), beside p2/11's `actor.type` (who it is).
- **touch**: an event that records that a person, or something acting for a person, **handled a
  record or ran a step** under a profile or in a place the tenant marked for it (R10–R14).
- **leaf, block, chain, anchor**: R22–R30.
- **retention class**: a label on an `event-types` entry that picks which chain and which
  retention window its rows belong to (R22a).

## 1. Scope

Inventory rows: new `core.audit.tamper-evidence`, `core.audit.actor-kinds`, `core.audit.touch`,
`core.audit.record-api`, `core.audit.verifiable-export`.

**The jobs.** A tenant (and its auditor) needs: (1) proof that the audit log was not edited,
reordered or thinned, that holds up outside the platform (a regulator can verify an export without
trusting the database); (2) to tell **who or what acted**: a person at a console, a person's
personal access token, a connected app, a module acting for a person, an AI agent acting for a
person, a service, the platform itself; (3) a record of when a person **touched** something (a
support agent reading a customer's record, an operator changing a price, an approver deciding a
step) without every integration inventing its own log; (4) one way for the platform, a module, a
flow and a tenant's own application to **record** an audit or touch event, and one way to **read**
them; (5) retention that differs by kind of event, and that keeps evidence and personal-data
erasure (p10/08) compatible.

**What this slice makes work.**

1. **`actor.kind`**, a closed member of every audit event, set by the producer from the verified
   credential (R1–R5).
2. **Touch events**: profile- and place-driven, written by the pipeline, with a flow-step form
   (R10–R14).
3. **One recording surface**: the Rust `kn_audit` API for services, a native-module port, a JSON:API
   resource and a flow tool, all of which write the same row and none of which lets a caller choose
   its own actor (R15–R19).
4. **One reading surface**: the `audit-events` collection with new filters, a record's trail, and a
   new permission (R20, R21).
5. **A tamper-evident store**: each row gets a leaf hash at insert; a sealer groups leaves into
   Merkle blocks, links each to the last and signs it; retention deletes whole blocks and leaves an
   anchor (R22–R33).
6. **Verification and export**: an online check, a downloadable bundle and an offline verifier
   (R34–R40).
7. **Redaction that keeps the proof valid**, for the personal members of an audit row (R41, R42).

**Out of scope.** Storing audit rows outside the platform's database (an external WORM store or SIEM:
a tenant subscribes to the `audit.block-sealed` event and writes it where it wants, R31). Detecting
a deleted row that was never sealed (R33 states the window). Making a database administrator who
also holds the signing key unable to rewrite history (R32 states what anchoring buys). Real-time
alerting rules on audit events. A tenant-visible log of **reads of the audit log** itself (to
confirm: p2/11 audits none today; §5 Q8).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/audit-chain.spec.ts`,
`audit-touch.spec.ts` and `audit-events.spec.ts` (new cases); `acceptance/authz` (permission cases).

## 2. Behavior

### Actor kinds

| # | Rule |
|---|---|
| R1 | `audit-event.v1` gains the required member `actor.kind` (a closed enum), set by the producer and checked by `kn_audit` before enqueue (`AuditError::Invalid` otherwise, p2/11 C4): `person` (a user signed in, assertion `amr` `oidc`), `token` (the user's personal access token, `amr` `pat`), `app` (a connected app's user token, `amr` `app`, p5/08), `service` (a service principal's own token, `amr` `service`), `delegated` (a module install acting for the user, `amr` `delegated` with `act`, p5/01), `agent` (as `delegated`, where the install's kind is `agent`, R3), `platform-admin`, `operator`, `system`, `anonymous`. It is a function of `actor.type` and the assertion, so no producer picks it freely: `kn_audit::Actor::from_assertion(&Claims)` is the one constructor a request-driven producer uses, and a test enumerates every `amr` value of `kn-assertion.v1` and fails when one has no kind. |
| R2 | The audit row stores it as the new column `actor_kind text NOT NULL` and the collection `audit-events` serves it as `actorKind` (filterable, R20). `actor.type` is unchanged: `user` covers `person`, `token`, `app`, `service`, `delegated`, `agent`; the others carry the same name in both. |
| R3 | **`actor.via` gains `kind` and `module`.** The existing `via` (p5/01 C18: `{type: "module", userId}`) becomes `{type: "module", userId, module, kind}`: `module` is the install's module id (`^[a-z][a-z0-9-]{0,62}$`), `kind` is `integration` or `agent`. `kind` is copied by core, when it builds the assertion's audit context, from a new optional manifest member `actorKind` (`integration`, the default, or `agent`; kn-protocol `manifest.v2`). kn-mcp's manifest sets `agent` (p5/14): every record written through an MCP client then reads "person via agent", not "person". An install cannot choose its own kind at run time: it is the distribution version's. (To confirm: that core's `kn-audit` context has the install's module id at the point the actor is built; if it carries only the principal's user id, the module id is looked up from `tenant_module` by principal under the request's transaction.) |
| R4 | A request that reached a service through a path with **no** assertion, or whose assertion fails verification, has no actor: `anonymous` (p2/11). A background job is `system`. A bootstrap command is `operator`. These need no new mapping. |
| R5 | `actor.kind` is part of the leaf (R22). An older row cannot be re-kinded: a row's kind never changes after insert (R30's column privileges). |

### Touch events

| # | Rule |
|---|---|
| R10 | A **touch** is an audit row of category `touch`. Three types are seeded in the `event-types` catalog (producer `kn-core`, scope tenant, retention class `touch`, R22a): `touch.record-written` (details `{collection, recordId, operation, changedFields, orgNode, run}`: `operation` `create`, `update` or `delete`; `changedFields` field **names**, never values; `run` the flow run id when the write is a flow's), `touch.record-read` (details `{collection, recordId, orgNode}`), and `touch.flow-step` (details `{flow, run, step, decision?, reason?}`). The target is `{type: "record", id: <recordId>, name: <collection>}` for the first two (`record` is added to the target-type enum, R19) and `{type: "flow-run", id: <run>}` for the third. They name ids, field names and statuses, never a value or a label. |
| R11 | **What marks a write as a touch is data.** (a) A profile attribute `touchMode` (`profiles.v1`: `none` (default), `writes`, `reads-and-writes`): every record write by an actor whose profile is marked is a touch, whatever the credential (`person`, `token`, `delegated`, `agent`). (b) A tenant setting `audit.touch.ancestor-actor` (tenant scope, boolean, seeded `false`): when `true`, a record write whose record's node is **strictly below** the actor's bound node (a person acting down the org tree, p9/06) is a touch, whatever the profile. (c) A flow's `record.update`-style tool call is a touch when the run's actor's profile is marked (the run writes as that user, p3/06). The condition is read in the write's own transaction from the actor's compiled profile and the node closure (no new registry, rule 3: the profile bundle is already broadcast). |
| R12 | **Reads.** A `touch.record-read` is emitted only for a profile marked `reads-and-writes`, only for a **record get** (not a list, a search or an export), and **coalesced** per `(tenant, actor, collection, recordId)` into one window of `audit.touch.read-window-seconds` (seeded 600, 10–86 400, tenant scope) with a `repeats` count (p2/11's coalescing, `coalescing` in `details`), so a staff member opening a record ten times produces one entry per window. A refused read (`403`, `404`) is no touch. |
| R13 | **Flow steps.** An approval decision (p3/11) and every flow step that stops for a person's input and resumes with their answer (to confirm which step kinds exist at the implementation: at least the approval decision) writes one `touch.flow-step` when the deciding person's profile is marked `writes` or `reads-and-writes`, with `reason` the person's comment when the step has one (the comment is **not** copied: only `reasonPresent: true`, §5 Q5), in the transaction of the decision. A step's `touch: true` option (a boolean on the step's config, default `false`) forces one regardless of profile, so a flow author can mark "a person did this here". |
| R14 | **A touch never blocks.** It is written in the same `TenantTx` through `kn_audit::enqueue` (p2/11 C4), so it commits or rolls back with the write; capacity-lane and member-limit refusals apply as to any audited action (p2/11 C13, C15, C18: `503`/`429` with nothing written). A deployment that cannot afford the capacity does not mark a profile. |

### Recording and reading: one surface

| # | Rule |
|---|---|
| R15 | **Services (Rust).** `kn_audit::enqueue*` stays the one write path of kn-core, kn-identity, kn-edge, kn-notify and kn-files. Its builder gains `.kind(ActorKind)` through `Actor::from_assertion` (R1) and `Target::record(collection, id)` (R10); nothing else about it changes. |
| R16 | **Native modules and installs** record through a new port `kn-core.audit` v1 (kn-protocol `schemas/ports/kn-core.audit.v1.schema.json`, `runtime: native`, `timeoutMs` 10 000, on core's internal listener as the other native ports): operation `record` with `{eventType, target?: {type, id, name?}, details}`. Core resolves the **actor from the verified call** (the install's principal and, for an acting route, the delegated user: `actor.type` `user`, kind `delegated` or `agent`, `via` set), never from the body. `eventType` must be an `event-types` entry that is `audit: true` and **owned by that module** (`owner: module:<id>`, p4/05 C20); `details` must validate against its `detailsSchema` and be at most 8 KiB (`400 VALIDATION_FAILED` at `/data/attributes/details`). A module without a declared `audit` capability in its manifest is refused (`403 CAPABILITY_NOT_DECLARED`). The row is written in a transaction of its own with the module's tenant; a refusal for capacity is `503`. (To confirm at implementation: whether a module can write an audit entry any other way today; none was found at `2112f4cbd`.) |
| R17 | **A tenant's own applications and flows** record through `POST /api/audit-records` (JSON:API; resource `audit-records`, a write-only log resource: `201` with the stored row's `id`, `occurredAt` and `eventType`, `Cache-Control: no-store`; no `GET`, reads are R20). Attributes: `eventType` (an entry of the tenant's catalog that is `audit: true` with `owner` `tenant`, **name prefix `custom.`**, category `custom` or `touch`), `target` (`type`, `id`, `name`), `details` (≤ 8 KiB, validated against the entry's `detailsSchema`), and `occurredAt` (optional, must be within `audit.record.max-skew-seconds` of now, seeded 300, 0–86 400; default now). It needs the new permission `WRITE_AUDIT` (R21). The **actor is the caller's**: user, kind from the credential (R1), `via` where delegated. A caller cannot name another actor, a `client` address or a tenant (the body has no such member; any member not listed is `400`). A flow writes the same row through the tool `audit.record` (kind `core`, input as this route's attributes, output `{id}`), as the run's actor. |
| R18 | **Tenant-defined audit types.** `event-types` accepts tenant rows with `owner` `tenant`: `name` `custom.<segment>(.<segment>)*` (each `^[a-z][a-z0-9-]{0,31}$`), `audit` true, `category` `custom` or `touch`, `severity`, `retentionClass` (R22a; `default` or `touch`), a `detailsSchema` (a JSON Schema draft 2020-12 subset: `type`, `properties`, `required`, `additionalProperties`, `enum`, `maxLength`, `maximum`, `minimum`, `format` `uuid`/`date-time`; no `$ref`, no `x-kn-personal` members: R41), and `description`. At most `audit.custom-types.max` types (seeded 50, 1–500). Needs `CUSTOMIZE_APPLICATION`; a rename or schema narrowing is refused while rows of the type exist (`409 IN_USE`). A tenant row never takes a platform name (`400 reserved`). (To confirm: `event-types` today is writable only by the distribution and by `moduleWrite: host` module rows, p4/05 C20; a `moduleWrite: user` path with the owner and prefix checks is added.) |
| R19 | The audit event's `target.type` enum gains `record` and `flow-run`. Nothing else about `audit-event.v1` changes except R1's `kind` and R3's `via` members and R22's stored (not wire) members. The producers' `details` types in `kn_audit::details` get the three touch types. |
| R20 | **Reading.** `GET /api/audit-events` (the existing read-only collection) gains these filters beside `eventType`, `category`, `user`, `occurredAt`: `filter[actorKind]` (`eq`, `in`), `filter[actor]`, `filter[via]` (the install's principal), `filter[targetType]`, `filter[targetId]`, `filter[correlationId]`, `filter[retentionClass]`, `filter[occurredAt][gte|lt]`; sorts by `occurredAt`; `include=actor,user` (as lookups already do). `audit-events` gains the attributes `actorKind`, `actorModule`, `actorViaKind`, `retentionClass`, `blockNo` (R25; null until sealed) and `redacted` (R41). **A record's trail** is the same collection filtered by `targetType=record&targetId=<id>` (and `targetName` for the collection): it needs `VIEW_AUDIT` and **read access to that record** (the pipeline's record authorization, p2/24; a caller who cannot read the record gets `404`, as p2/30 R11). The page size is clamped to 200. |
| R21 | **Permissions.** New system permissions (catalog, `setupGrade: true`, `dataActions` empty, `delegationGrantable: false`): `VIEW_AUDIT` (read every audit row, export and verify, R34–R37) and `WRITE_AUDIT` (R17). `audit-events`' read gate becomes `MANAGE_USERS` **or** `VIEW_AUDIT` (the collection's `readPermission` list already means any of; to confirm). Neither is implied by `MODIFY_ALL_DATA`. The agent tier of `POST /api/audit-records` is `{expose: tool, tier: write, gate: {system: WRITE_AUDIT}}`; of the export and verification resources `never` / `refused` (a person's act). |

### Retention classes

| # | Rule |
|---|---|
| R22a | **A retention class** is a text on an `event-types` entry (`retentionClass`, default `default`; seeded `touch` on the touch types). The setting `audit.retention.class-days` (tenant and platform scope, guard setting, an object `class → days`, each 30–3 650; seeded `{}`) overrides `audit.retention-days` per class; a class not named uses `audit.retention-days` (seeded 365). `core.audit.retention` (p3/04 C10) keeps its shape and its dry-run setting, and deletes **per class**, **whole sealed blocks only** (R29), and nothing for a tenant under a legal hold that suspends it (p10/08 R33). |

### The tamper-evident store

| # | Rule |
|---|---|
| R22 | **Leaf hash.** The audit writer computes, in the transaction that inserts the row, `leaf = SHA-256("kn-audit-leaf-v1" ‖ 0x00 ‖ tenantId ‖ id ‖ JCS(stable))` where `stable` is the RFC 8785 form of the object `{occurredAt (µs, UTC), eventType, category, severity, actor: {type, kind, userId, tenantId, via, orgNode, orgAssignment}, user, target: {type, id}, correlationId, details'}` and `details'` is `details` with every `x-kn-personal` member (R41) replaced by `null`; and, for each **personal member** present in the row (`actorLogin`, `clientIp`, `userAgent`, `targetName`, and each `x-kn-personal` `details` path), a **commitment** `SHA-256("kn-audit-commit-v1" ‖ 0x00 ‖ salt ‖ name ‖ 0x00 ‖ JCS(value))`, the commitments sorted by name, appended to the hashed bytes as `JCS({commitments})`. The row stores `leaf bytea`, `salt bytea` (16 random bytes, per row) and `retention_class text`. A change to **any** stable member, or to a personal member without its commitment staying valid, changes the leaf. The leaf's input is specified by golden vectors (`kn-protocol/schemas/events/examples/audit-leaf.golden.json`, as `audit-digest.golden.json` is for the wire digest), shared by the writer, the verifier and the offline tool. |
| R23 | **The wire digest is unchanged.** p2/11's `Digest` (provenance headers and body bytes) identifies an event for receipts and de-duplication; the leaf identifies the **stored** row. They never substitute for each other. |
| R24 | **Chains.** There is one chain per `(tenant, retention class)` and one per class for the platform audit table. A chain is a sequence of blocks numbered from 1 with no gap. A tenant has as many chains as it uses classes (at most `1 + audit.custom-types.max`'s distinct classes, in practice 2). |
| R25 | **A block** (table `audit_block`; `platform_audit_block` for the platform) has: `tenant_id`, `class`, `block_no` (bigint), `prev_hash` (32 bytes; 32 zero bytes for block 1, or the anchor's hash after truncation, R29), `leaf_count` (1–`audit.chain.max-block-rows`), `root` (the Merkle root of the block's leaves in `block_pos` order, RFC 6962 hashing with the domain prefixes `0x00` leaf and `0x01` node, over the stored `leaf` values), `sealed_at`, `signer_kid`, `block_hash` and `signature`. `block_hash = SHA-256("kn-audit-block-v1" ‖ 0x00 ‖ tenantId ‖ class ‖ block_no ‖ prev_hash ‖ root ‖ leaf_count ‖ sealed_at(µs) ‖ signer_kid)`; `signature` is ES256 (P-256, `aws-lc-rs`, JWS-style raw `r‖s`) over `block_hash`. Each audit row gets `block_id` and `block_pos` (0-based) when its block is sealed; both are null before. |
| R26 | **The sealer** is the job `core.audit.seal` (core, tenant scope for tenant chains and a platform-scope run for the platform chain, `runsAs: system`; seeded `scheduled-jobs` row `audit-seal`, every minute; `overlap: skip`). For each class of the tenant it takes the tenant's `audit-chain:<class>` advisory lock, selects the rows with a null `block_id` of that class ordered by `(created_at, id)`, at most `audit.chain.max-block-rows` (seeded 10 000, 100–100 000), and, if there is at least one **and** (the oldest is older than `audit.chain.seal-seconds` (seeded 60, 10–3 600) **or** there are `max-block-rows` of them), writes the block and sets `block_id`/`block_pos` on its rows, all in one `TenantTx`. It signs with the active signing key (R27). An idle tenant seals nothing. A sealer crash leaves unsealed rows and no half block. A tenant's seal is bounded to `audit.chain.max-blocks-per-run` blocks per run (seeded 10). |
| R27 | **Signing keys.** A platform table `audit_signing_key` (`kid` the RFC 7638 thumbprint of the public key, `public_jwk`, `wrapped_private` sealed with the platform `vault` data key of spec p10/18 R38's slot with the AAD bound to the `kid`, `state` `ACTIVE`/`RETIRED`, `created_at`, `retired_at`) holds ES256 pairs as the module signing keys do (p4/02 C2: platform rows, sealed in the vault envelope, a `ConfigChanged` for `audit-signing-keys` makes every replica reload). Exactly one is `ACTIVE`. The job `core.audit.rotate-signing-key` (seeded row, daily 04:29 UTC) rotates a key older than `audit.chain.signing-key-max-age-days` (seeded 365, 30–3 650); a rotation never deletes the old public key. **Public keys are public**: `GET /api/audit-signing-keys` (JSON:API, read-only, any signed-in caller with `VIEW_AUDIT`) serves `kid`, `publicJwk`, `state`, `createdAt`, `retiredAt`; the private half has no `Serialize` (rule 5). A key whose private half does not open (p10/18's `key-revoked`) stops sealing (`kn_audit_seal_failures_total{reason="key"}`, an alert) and fails the job, never signs with another key. |
| R28 | **Append-only is enforced by privilege, not by convention.** The application role (and `kn_org_root`, which mirrors it, p9/03 R6) holds on `audit_event`, `platform_audit_event`, `audit_block` and `platform_audit_block`: `SELECT`, `INSERT`, and `UPDATE` **only** on the columns `block_id`, `block_pos` (sealing) and the redactable columns (R41); **no** blanket `UPDATE`, **no** `DELETE`, no `TRUNCATE`. Deleting is the one SECURITY DEFINER function `audit_retention_delete(tenant, class, through_block_no)` (R29), owned by the migration role; redaction is `audit_redact(tenant, id, member...)` (R41). A column-grant test reads `information_schema.column_privileges` and fails on a drift; a second test confirms an `UPDATE audit_event SET details = …` and a `DELETE` fail with `42501`. `mirror-app-grants` (p9/03 R6) keeps the contract: the implementer proves the mirror does not widen it. (To confirm at implementation: that no other service's role holds write on these tables; kn-identity and kn-notify write only through the queue.) |
| R29 | **Retention deletes whole blocks, oldest first, and keeps an anchor.** `core.audit.retention` selects for each class the **oldest blocks whose newest row is older than the class's cutoff**, and calls `audit_retention_delete` for the range, which in one transaction deletes the blocks' rows and the block rows **except** that it writes `audit_chain_anchor(tenant, class, through_block_no, through_block_hash, deleted_rows, deleted_at)` (one row per class, replaced in place, the only mutable row of the chain) so the next block's `prev_hash` still resolves and a verifier starts at the anchor. A block is never partly deleted. A row not yet sealed is never deleted by retention: if it is older than the cutoff it is sealed first (R26) and goes with the next run. `audit_storage_usage` and `audit.retention-applied` (p2/11, p3/04) are updated as today, the latter now naming the class and the block range. |
| R30 | A row's stable members are immutable: R28's privileges make it a database error, and the writer never updates a row it inserted (p2/11: "inserted by the audit writer, never updated"). |
| R31 | **Anchoring outward.** Each sealed block enqueues, through the outbox, the platform event `audit.block-sealed` (subject `kelta.event.audit.block-sealed.<tenantId>`, stream `KELTA_EVENTS`; payload `{class, blockNo, blockHash, root, leafCount, sealedAt, signerKid}`, no row data). A tenant (or a module) that wants an external, write-once copy subscribes (a flow trigger on the event type, p3/09, or a module's `events` capability, p4/05) and writes it to a store of its choice (an object store with retention lock, a ledger service, an email to the auditor). The platform does not run that store (§5 Q1). |
| R32 | **What this does and does not prove**, stated in `docs/audit.md` and in the export manifest: (a) with R28's privileges, an attacker with only application-level access cannot change or delete a row, a leaf or a block; (b) an attacker with **database write but not the signing key** who edits a sealed row, deletes one, inserts one, or reorders or removes blocks is detected by a verifier (R35's failure kinds), because the leaf, the root, the chain link or the signature stops matching; (c) an attacker with database write **and** the signing key can rewrite the chain from some block onward; an **external anchor** (R31) from before that point detects it, which is why the event exists; (d) rows inserted and deleted **within one seal interval** (R26: `audit.chain.seal-seconds`, 60 by default, plus a backlog) are not covered, and the producers' own receipts (p2/11) are the evidence for that window. |
| R33 | **Failure is loud.** A verification failure (R35) is an alert (`kn_audit_chain_failures_total{kind}`), not a request failure: audit reads and writes keep working. |

### Verification and export

| # | Rule |
|---|---|
| R34 | **Verify online.** `POST /api/audit-verifications` (JSON:API; a log resource `audit-verifications`; needs `VIEW_AUDIT`, a signed-in session) with optional `class`, `fromBlock`, `toBlock` (default: the whole chain from its anchor) and `sampleRows` (0–`audit.verify.max-sample-rows`, seeded 100 000: the number of rows to recompute leaves for; default all rows of the range up to the cap). It enqueues the job `core.audit.verify` and answers `201` with `status` `PENDING`; the job moves it to `OK` or `FAILED` and fills `checkedBlocks`, `checkedRows`, `firstFailure` (R35). It reads through its own `TenantTx` batches and never writes audit data. At most `audit.verify.max-concurrent` runs per tenant (seeded 1). |
| R35 | **What a verifier checks**, per block in order from the anchor (or block 1): (1) `prev_hash` equals the previous block's `block_hash` (or the anchor's); (2) `block_no` follows with no gap (`missing-block`); (3) the signature verifies under the `kid`'s public key, which exists and was `ACTIVE` at `sealed_at` (`bad-signature`, `unknown-key`); (4) `leaf_count` equals the rows with this `block_id` (`count-mismatch`); (5) each row's recomputed leaf equals its stored `leaf` (`leaf-mismatch`), using the stored personal members and `salt`, or, for a redacted member, its stored commitment (R41); (6) the Merkle root over the stored leaves equals `root` (`root-mismatch`); (7) `block_hash` recomputes (`hash-mismatch`). `firstFailure` is `{class, blockNo, kind, rowId?}`; the run stops at the first failure and reports how far it got. |
| R36 | **Export.** `POST /api/audit-exports` (resource `audit-exports`; `VIEW_AUDIT`, a signed-in session) with `class` (optional), `from`, `to` (RFC 3339; the range is expanded to whole blocks), `format` `kn-audit-export.v1`. The job `core.audit.export` builds the bundle as parts in `audit_export_part` (as p9/12 R32's `org_node_export_part`: `export_id`, `n`, `name`, `media_type`, `bytes`, `sha256`, `rows`): `manifest.json` (tenant id, class, block range, row and block counts, the anchor if any, **every public key** of every `signer_kid` in the range, the part digests, the format version, the statement of R32), `blocks.ndjson` and `events.ndjson` (gzip JSON Lines, ≤ 8 MiB compressed per part; each row carries its stored members, `salt`, `leaf`, `blockNo`, `blockPos`, the `commitments` and, for a redacted member, `null` for the value), and `README.txt` (the verifier's command). The bundle is bounded by `audit.export.max-rows` (seeded 5 000 000) and, per tenant, `audit.export.max-bytes` (seeded 2 GiB; a request over either is `409 EXPORT_TOO_LARGE` with the first range that fits). The requester alone fetches it: `GET /api/audit-exports/{id}/parts/{n}` (`application/gzip` or `application/json`, `Cache-Control: no-store`), signed-in session only; parts are deleted `audit.export.keep-days` after completion (seeded 7, 1–90) and on `DELETE`. A fetch is audited `audit-export.downloaded`. |
| R37 | **Offline verification.** The pure functions of R35 live in `kn_audit::verify` (no database, no network: bytes in, a verdict out), and `kn audit verify <dir|file…>` (the `kn` binary and the standalone `kn-cli`) runs them over an export. Exit `0` verified, `1` failed (names the first failure as R35), `78` unreadable bundle. It needs nothing from the platform but the bundle (the keys are in the manifest). The same crate and the golden vectors (R22) are published in the SDK mirror, so an auditor can build the verifier from source. |
| R38 | **Exports and verification are audit events too** (R15's path; category `audit`): `audit-export.created`, `.downloaded`, `.erased`, `audit-verification.completed` (status, counts, `firstFailure.kind`), `audit-signing-key.rotated`, `audit-chain.truncated` (R29: class, block range, row count, one per retention run per class). They carry ids, counts and kinds only. |
| R39 | **Reading the audit log is not audited here** (§5 Q8), but an export fetch is (R36). |
| R40 | **Platform audit** (`platform_audit_event`, p2/11 C8) takes R22–R29 and R34–R37 unchanged under platform-admin routes `/{slug}/api/admin/audit-*` (same resources, platform scope; a platform admin on a signed-in session). Its chain is per class with a `platform` owner and the same signing keys. |

### Redaction (personal members) and erasure

| # | Rule |
|---|---|
| R41 | **Personal members are redactable without breaking the proof.** The personal members are exactly: `actorLogin`, `clientIp`, `userAgent`, `targetName` (the `audit-events` columns) and every `details` path whose entry's `detailsSchema` marks `x-kn-personal: true` (a new JSON Schema annotation; the seeded entries that carry a login, an address or a name are annotated). `audit_redact(tenant, id, member…)` (SECURITY DEFINER, R28) sets each named member to null (and removes its `details` path) and records the member in the row's `redacted text[]`, **leaving `leaf`, `salt` and the commitments untouched**. The leaf is unchanged by redaction because the leaf commits to the value, not contains it (R22); a verifier recomputes the leaf from the value when it is present and takes the commitment when it is not (R35.5). A redacted row's other members, and the block, still verify. |
| R42 | **Who calls it.** Only the erasure path of p10/08 (R46: an anonymized `users` subject: the rows whose `user_id` or `actor_id` is the user, and rows whose `actor_login` is that user's login) and the tenant-scope operator command `kn audit redact --tenant <slug> --user <id>`. There is no API to redact; a redaction is audited (`audit-row.redacted`, ids and member names, a count) and counted in `kn_audit_redactions_total`. A redaction removes only personal members; the user's id (a pseudonym), `eventType`, times and targets stay, which is the evidence the audit exists to keep. |

### Settings and capacity

| # | Rule |
|---|---|
| R43 | Every number in this slice is a setting with a seeded default and `category: audit` in `setting-definitions.json` (platform scope unless stated; tier and tenant where a tenant may want it different): R12, R17, R18, R22a, R26, R27, R34, R36. The seal and the leaf add one SHA-256 per row and a Merkle fold per block: `kn_audit_seal_seconds` and `kn_audit_blocks_total{class}` are metrics, and the audit storage watermarks of p2/11 (`audit_storage_usage`) count the block and anchor rows. |
| R44 | **Security paths.** This slice adds, with spec `p10/19` and a reason each: the audit seal, verify and export modules and their migration, the `audit_signing_key` migration, `kn-audit/src/verify.rs` and `leaf.rs` (the crate's `src/` is already listed), and `/kn-protocol/schemas/events/examples/audit-leaf.golden.json`; `scripts/codeowners.py` regenerates CODEOWNERS in the same PR. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Every audit event carries a closed `actor.kind`; `via` carries `module` and `kind`. | yes | R1–R3: "who acted" is a question every auditor asks, and an agent must be told from its person. |
| C2 | The audit table is append-only **by privilege**: no blanket `UPDATE`, no `DELETE`, one redaction function and one retention function. | operators | R28: p2/11 said "never updated" as a convention. |
| C3 | Retention deletes whole sealed blocks by class and leaves an anchor, instead of row-by-row by age. | operators | R29: deleting rows individually would break the chain. |
| C4 | A leaf hash and a block signature per row and block, and an `audit.block-sealed` event. | yes (new members, new event) | R22–R31. |
| C5 | New resources `audit-records` (write-only), `audit-verifications`, `audit-exports`, `audit-signing-keys`; new filters on `audit-events`; new permissions `VIEW_AUDIT`, `WRITE_AUDIT`. | yes | R15–R21, R34–R37. |
| C6 | `event-types` accepts tenant rows (`custom.*`) and a `retentionClass`. | yes | R18, R22a. |
| C7 | Touch events and a `touchMode` profile attribute and a `touch` step option. | yes | R10–R14. |
| C8 | `audit-events` is readable with `VIEW_AUDIT` as well as `MANAGE_USERS`. | yes | R21: reading the audit log should not need the right to manage users. |
| C9 | `audit.retention-days` stays the default; `audit.retention.class-days` overrides per class. | yes | R22a; rule 1. |
| C10 | Producers must set `actor.kind` (a required member, one change across kn-core, identity, edge, notify, files). | no | Nothing is in production; no expand/contract. |

## 4. Not ported

Nothing from today's Kelta (it has no tamper evidence, no kind, no recording API). Not built:
an external audit store run by the platform, real-time alert rules, an audit of audit-log reads
(§5 Q8), a hash chain over **every row** with a global order (R24 chooses blocks), and signing by a
KMS (the signing key is a sealed row like the module signing keys; p10/18's KMS can later hold it).

## 5. Open questions

For Craig. Each has my recommendation.

1. **External anchoring.** R31 publishes `audit.block-sealed` and leaves the write-once store to
   the tenant. *Recommend that for now*: it keeps the platform from running a WORM store, and any
   subscriber can hold the anchors. A later slice can add a built-in sink (an object store with
   retention lock) as a module.
2. **Signing key: sealed row or KMS-signed?** R27 follows the module signing keys (a sealed row,
   rotated by a job). *Recommend that*: p10/18 already protects the platform data key with the KMS,
   so the private half is at rest under it; KMS-native signing is a later optimization with an
   added trust edge.
3. **Reads as touches.** R12 is opt-in per profile and coalesced. *Recommend opt-in, default `none`*:
   most tenants want writes only; the ones that need "support looked at this record" turn it on for
   the support profile.
4. **Who may write custom audit types and records.** R17, R18 allow a tenant with `CUSTOMIZE_APPLICATION`
   and `WRITE_AUDIT`. *Recommend yes*: it is how a tenant's own application joins one audit log
   instead of keeping a second, and the actor cannot be forged (R17).
5. **A touch's reason.** R13 records `reasonPresent`, not the comment, because a free-text reason can
   hold personal data and audit rows are retained. *Recommend that*; a tenant that wants the text
   writes a `custom.*` event with a `detailsSchema` that allows it, in a class with its own
   retention, and accepts the data-protection consequences. Alternatively, mark the member
   `x-kn-personal` so redaction (R41) can remove it later.
6. **How precisely to identify an agent.** R3 gives `kind: agent` and the install's module id, not
   which MCP client or which model. *Recommend kind only now*: the tokens carry no stable client
   identity (p5/14 C10), and inventing one is a separate slice.
7. **One chain per class, not per tenant.** R24. *Recommend per class*: it makes whole-block
   retention by class possible (R29) at the cost of a handful of chains per tenant.
8. **Audit the audit log's own reads?** R39 does not. *Recommend not now*: a read of the audit log by
   a `VIEW_AUDIT` holder is a normal, frequent act; an export fetch (the thing that leaves the
   platform) is audited. A tenant that wants more marks `VIEW_AUDIT` profiles `touchMode: reads-and-writes`
   and a later slice adds a touch for it.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `kn_audit::event::tests::kind_is_required_and_derived_from_the_assertion`, `::every_amr_value_has_a_kind`; `audit-events.spec.ts › actorKind is stored and filterable` | kn-sdk-rust unit; `acceptance/api` (black-box) |
| R3 | `audit-events.spec.ts › a record written through an agent module reads "person via agent"`; `core_metadata::actor::tests::via_carries_module_and_kind` | black-box; kn-core unit |
| R4, R5 | `kn_audit::event::tests::no_assertion_is_anonymous`; `audit-chain.spec.ts › a row's kind cannot change` | unit; black-box |
| R10 | `audit-touch.spec.ts › a write under a touch profile emits touch.record-written with names, never values` | black-box |
| R11 | `audit-touch.spec.ts › a profile's touchMode, the ancestor-actor setting and a flow's run each mark a touch`; `acceptance/org-tree › an ancestor writing down is a touch only with the setting` | black-box |
| R12 | `audit-touch.spec.ts › a record get coalesces to one touch per window; a list, a 404 and a 403 emit none` | black-box |
| R13 | `audit-touch.spec.ts › an approval decision by a marked profile writes touch.flow-step with reasonPresent`; `› a step's touch option forces one` | black-box |
| R14 | `kn_core::audit_writer::it::a_touch_rolls_back_with_its_write`; `audit-touch.spec.ts › a full lane refuses the write with 503 and nothing is written` | kn-core DB; black-box |
| R15 | `kn_audit::queue::tests::target_record_and_actor_from_assertion` | kn-sdk-rust unit |
| R16 | kn-sdk-rust `kn_module::audit::tests::record_port_uses_the_call_actor`; `acceptance/platform-modules/audit-port.spec.ts › a module records an owned type, not another's; a body cannot name an actor; an undeclared capability is 403` | kn-sdk-rust; black-box |
| R17 | `audit-touch.spec.ts › POST /api/audit-records writes the caller's row; extra members are 400; skewed occurredAt is 400`; `› the flow tool writes as the run's actor` | black-box |
| R18 | `audit-events.spec.ts › a tenant defines a custom.* type, a narrowing is IN_USE, a platform name is reserved` | black-box |
| R19 | kn-protocol schema tests for the target enum; `scripts/audit-contract.test.mjs` | protocol |
| R20 | `audit-events.spec.ts › the new filters, sorts and includes`; `› a record's trail needs VIEW_AUDIT and read of the record, else 404` | black-box |
| R21 | `acceptance/authz › VIEW_AUDIT and WRITE_AUDIT are not implied by MODIFY_ALL_DATA; MANAGE_USERS still reads audit-events` | authz |
| R22a | `audit-chain.spec.ts › per-class retention deletes only whole blocks past the class's cutoff`; `kn_core::records_it::retention::audit_class_days` | black-box; kn-core DB |
| R22, R23 | `kn_audit::leaf::tests::golden_vectors` (`audit-leaf.golden.json`), `::any_stable_member_changes_the_leaf`, `::a_personal_member_is_committed_not_contained`; `kn_core::audit_writer::it::leaf_is_stored_with_the_row` | kn-sdk-rust unit; kn-core DB |
| R24, R25 | `kn_core::audit_writer::it::blocks_are_per_class_and_gapless`; `kn_audit::merkle::tests::rfc6962_roots` | kn-core DB; unit |
| R26 | `kn_core::audit_chain::it::sealer_seals_on_age_or_size_and_never_a_half_block`; `::a_crash_leaves_no_partial_block`; `audit-chain.spec.ts › a row is in a block within the seal interval` | kn-core DB; black-box |
| R27 | `kn_core::audit_chain::it::signing_key_rotation_keeps_old_public_keys`; `audit-chain.spec.ts › the public keys are served and the private half never is`; `::an_unopenable_key_stops_sealing` | kn-core DB; black-box |
| R28 | `kn_core::audit_chain::it::column_privileges_are_exactly_these`; `::update_and_delete_fail_with_42501`; `kn-db::tests::mirror_does_not_widen_audit_privileges` | kn-core DB; kn-sdk-rust DB |
| R29 | `kn_core::audit_chain::it::retention_deletes_whole_blocks_and_writes_an_anchor`; `::an_unsealed_old_row_is_sealed_first`; `audit-chain.spec.ts › a verification after retention starts at the anchor and passes` | kn-core DB; black-box |
| R30 | `kn_core::audit_writer::it::the_writer_never_updates_a_stable_member` | kn-core DB |
| R31 | `kn-protocol examples audit.block-sealed.json validate`; `audit-chain.spec.ts › a sealed block publishes its anchor event` | protocol; black-box |
| R32 | `audit-chain.spec.ts › the export manifest carries the statement of what is and is not proved` | black-box |
| R33 | `kn_core::audit_chain::tests::failure_is_a_metric_not_a_request_failure` | kn-core unit |
| R34, R35 | `audit-chain.spec.ts › a clean chain verifies OK; each tamper (edit a row, delete a row, insert a row, swap two blocks, drop a block, forge a signature, remove the key) fails with its own kind`; `kn_audit::verify::tests::each_failure_kind` | black-box (tampers by direct SQL as the migration role); unit |
| R36 | `audit-chain.spec.ts › an export is built, fetched only by the requester, bounded, and erased after its keep days`; `kn_core::audit_export::it::parts_are_digested` | black-box; kn-core DB |
| R37 | `kn_audit::verify::tests::verifies_an_export_with_no_database`; `kn::tests::audit_verify_command_exit_codes`; `audit-chain.spec.ts › kn audit verify accepts the export and rejects an edited one` | unit; kn unit; black-box |
| R38 | kn-protocol `audit.audit-export.*.json` etc. validate; `audit-chain.spec.ts › exports, verifications and rotations are audited` | protocol; black-box |
| R40 | `acceptance/platform/tests/platform-audit-chain.spec.ts › the platform chain seals, verifies and exports` | black-box |
| R41, R42 | `audit-chain.spec.ts › a redacted row still verifies and the redaction is audited`; `kn_core::audit_chain::it::audit_redact_changes_only_personal_members`; `kn audit redact` cases | black-box; kn-core DB |
| R43 | `core_settings::seed::tests::audit_chain_settings_have_seeded_defaults` | kn-core unit |
| R44 | `scripts/codeowners.py --check` in CI | CI |
| C1–C10 | the cases of their rules; kn-protocol schema, `errors.yaml` and `event-types` checks | protocol |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/events/audit-event.v1.schema.json` (`actor.kind`, `actor.via.module`/`kind`,
the target enum), `event-types.v1.yaml` (the seeded entries of R10, R38, with `retentionClass`
and the `x-kn-personal` annotations, and `examples/audit.*.json`), `examples/audit-leaf.golden.json`
(R22), `schemas/internal/kn-assertion.v1.schema.json` (no change expected; to confirm that `act`
plus the install's module id are derivable), the manifest schema (`actorKind`),
`schemas/ports/kn-core.audit.v1.schema.json` (R16), `openapi/core/audit.yaml` (the new resources,
the new filters, the new permission gates, `x-kn-agent` tiers, `session-only` where R34/R36
say so), the system collection `audit-events` and the new `audit-records`, `audit-verifications`,
`audit-exports`, `audit-signing-keys` (and their platform twins), `profiles.v1` (`touchMode`), the
flow step schema (`touch`), `metadata/system/records/permissions.json` (`VIEW_AUDIT`, `WRITE_AUDIT`),
the platform `setting-definitions.json`, the seeded `job-types.json` and `scheduled-jobs.json` rows
(`core.audit.seal`, `.verify`, `.export`, `.rotate-signing-key`), and the generated types
(`pnpm generate`). kn-core: migrations (the audit columns, `audit_block`, `audit_chain_anchor`,
`audit_signing_key`, `audit_export_part`, the column grants and the two SECURITY DEFINER functions),
the writer, the seal and verify modules. kn-sdk-rust: `kn-audit` (`leaf`, `merkle`, `verify`,
`Actor::from_assertion`, catalog and details), `kn-module` (the port client). kn: `kn audit`.
`.github/security-paths.yaml` (R44).

## 8. Docs to update

`kn-core/CLAUDE.md`, `kn-core/docs/events.md` (→ Audit: kinds, blocks, `audit.block-sealed`),
`kn-core/docs/system-collections.md`, `schema.md`, `settings.md`, a new `kn-core/docs/audit.md`
(the chain, R32's statement, the verify and export runbooks), `kn-core/docs/runbooks/` (a verification
failure runbook), `kn-sdk-rust/crates/kn-audit/README`, `.claude/docs/kn-binary.md` (`kn audit`),
p2/11's status line (extended by this slice), the specs index in `specs/p10/README.md`,
`inventory/features.yaml` (five rows), this status line. A **security PR**: it changes the audit
writer and its table privileges, adds a signing key and a verification contract, so it waits for
Craig's review (CLAUDE.md rule 10).


## Implementation outcomes (first piece, 2026-12-16)

Built: R1-R9 (the `actor.kind` contract, kn-core's verified-credential mapping, `via.module` and `via.kind`
in the contract, the module manifest `actorKind`), the catalog entries and event types of R10-R21's
events, and R22-R25 and R35 as a library in kn-audit (`canonical`, `merkle`, `block`, `leaf`, `verify`)
with golden vectors computed by an independent script. Resolved "to confirm" items:

- The module id of `via` is resolved by the writer from `tenant_module` by the principal, not carried in
  the `Actor`. Kind comes from the manifest `actorKind` (`integration` by default, `agent`).
- No seeded `details` path carries a login, address or name, so no `x-kn-personal` annotation is seeded;
  the annotation exists for tenant types and future entries.
- R10's `reason` is the `reasonPresent` boolean (R13, Q5).
- `audit.block-sealed` is a non-audit event on `KELTA_EVENTS`, subject `kelta.event.<tenantId>.audit.block-sealed`
  (the module `events` subscription is the route to it, a flow cannot trigger on it).
- Rows and chain keys use `block_no`, not `block_id`: the chain key is (tenant, class, block_no).
- Redaction goes through the SECURITY DEFINER function only; the app role would get UPDATE on `block_no`
  and `block_pos` only (stricter than the spec's "and the redactable columns"). A redacted `details`
  path is set to null, never removed. Rows that exist before the migration get a legacy leaf the
  verifier does not recompute.
- A module's "audit capability" is the port `kn-core.audit` in its manifest `requires`.
- R22a numbering is left as is.
- The app role's column-level UPDATE grant is not mirrored to `kn_org_root` by kn-db's `mirror_app_grants`
  (it reads table-level ACLs); the migration must grant it to `kn_org_root` explicitly or the mirror must
  be extended, with a `mirror_does_not_widen_audit_privileges` test.
- The `ERASURE` write source (p10/04 ledger) and `erasureDeleteAllowed` forced false on ledger collections
  are not yet done (p10/08).

## Implementation outcomes (second piece, 2026-12-16)

Built: `0310_audit_store.sql` (columns, `audit_block`, `audit_chain_anchor`, `audit_signing_key`,
`audit_verification`, `audit_export`, `audit_export_part`, `audit_touch_window`, the platform twins, the column
grants, the seal guard trigger, `audit_retention_delete`, `platform_audit_retention_delete`,
`audit_redact`); kn-db's `mirror_app_grants` now mirrors column-level privileges (test
`mirror_does_not_widen_audit_privileges`); `kn_core::audit_chain` (`Stored` the writer's leaf, `keys`,
`seal`, `retention`, `verify`, `rows`, `cli`); the job types `core.audit.seal` and
`core.audit.rotate-signing-key` and their seeded schedules; the `audit.chain.*`, `audit.verify.*`,
`audit.export.*`, `audit.touch.*`, `audit.record.*`, `audit.custom-types.max` and `audit.retention.by-class`
settings; `VIEW_AUDIT` and `WRITE_AUDIT`; `audit-events`' `actorKind`, `actorViaModule`, `actorViaKind`,
`retentionClass` and `blockNo` attributes and its `VIEW_AUDIT` read gate.

Decisions and spec changes:

- **The settings key is `audit.retention.by-class`**, category `retention`: core-settings' name check
  refuses a `-days` suffix on a non-integer, and its retention test wants every `*retention*` key in
  category `retention`. R22a and R43 read accordingly.
- **Every new table has a `uuid` id** (`PRIMARY KEY (tenant_id, id)` on the tenant tables) with the chain key
  `(tenant, class, block_no)` as a `UNIQUE`: the schema conventions (ids are uuid) apply to chain tables too. The
  tenant tables are tree-scope exceptions (tenant-wide ledgers, read and written at the root).
- **The application role holds no privilege at all on `audit_signing_key`**: only the owner's `PlatformTx`
  reaches it (forced RLS, no policy), so `UPDATE (state, retired_at)` is not granted.
- **The ring is read per use, never cached** (rule 3): no `ConfigChanged` for `audit-signing-keys` is needed
  until the verify and export routes cache keys; the sealer opens the active key once per run.
- **`core.audit.rotate-signing-key` is a tenant-schedulable type** (scopes `tenant`, `platform`): the seeded
  schedule runs it per tenant and the rotation is idempotent under an advisory lock, because the job engine has
  no platform-only schedule yet.
- `core-jobs`' `retention::audit` is replaced by `kn_core::audit_chain::retention` (whole blocks, per class).
  `audit_retention_delete` runs as the owner, inside the caller's tenant transaction, so the table's
  `tenant_isolation` still bounds it.
- `kn audit redact` redacts the user's rows through `audit_redact` but does not yet write its
  `audit-row.redacted` entry.


## Implementation outcomes (third piece, 2026-12-16)

Built: `kn_core::audit_chain::{api, export, verify_job}`; the routes `POST|GET /api/audit-verifications`,
`GET /api/audit-verifications/{id}`, `POST|GET /api/audit-exports`, `GET|DELETE /api/audit-exports/{id}`,
`GET /api/audit-exports/{id}/parts/{n}` and `GET /api/audit-signing-keys` (contract
`kn-protocol/openapi/core/audit-chain.yaml`, resource schemas `audit-verification`, `audit-export` and
`audit-signing-key`, error codes `AUDIT_NEEDS_SESSION`, `AUDIT_VERIFICATION_BUSY`, `EXPORT_TOO_LARGE`); the
queue kinds `core.audit.verify` and `core.audit.export`; the retention sweep's export expiry; `audit-row.redacted`
from `kn audit redact` and `audit-chain.truncated` from retention; the scan
`audit_export_parts_are_read_only_by_their_routes`; DB tests `export_parts_are_digested_and_verify_offline` and
`export_is_bounded_and_the_range_expands_to_blocks`; the acceptance spec `audit-chain.spec.ts` (written, not run).

Decisions and spec changes:

- **Verify and export are queue kinds, not `job-types` rows.** The routes enqueue an ordinary one-shot queue job
  (as p9/12's export does) carrying the resource id; `core.audit.verify` and `core.audit.export` are the queue
  kinds, not seeded `job-types` entries (a job type is a scheduled, parameter-less run: `core.audit.seal`,
  `core.audit.retention`, `core.audit.rotate-signing-key`). R26/R34/R36 read accordingly.
- **The read side is custom, not a generic collection.** `audit-verifications`, `audit-exports` and
  `audit-signing-keys` are served by the chain's own handlers (list with `page[size]` only, at most 100, newest
  first; one by id), because the platform key table has no tenant policy and an export is the requester's alone.
  They are not `system collections`; the generic record API does not serve them.
- **An export's parts**: part 1 is `manifest.json` (it lists the data parts, not itself or the README), then
  `blocks-1.ndjson.gz`, `events-<k>.ndjson.gz` and a last `README.txt`. `class` defaults to `default` (an export is
  one chain). The range is expanded to the blocks that hold a row with `occurredAt` in `[from, to)`. The anchor is in
  the manifest only when the range starts at the chain's first stored block; otherwise a verifier trusts the first
  block's `prev_hash` as given and checks the links after it.
- **`EXPORT_TOO_LARGE`** is `409` at the request for a range over `audit.export.max-rows`; a bundle past
  `audit.export.max-bytes` (tenant total of held parts) ends `FAILED` `EXPORT_TOO_LARGE`.
- **`sampleRows`** is accepted and bounded by `audit.verify.max-sample-rows` but not yet applied: a verification
  always recomputes every row's leaf of the range.
- **Fixed**: the online verifier passed the anchor to the walker even for a range starting after the chain's first
  stored block, which failed `missing-block`; it passes it only when the range starts right after the anchor.
- **Fixed**: `inventory/features.yaml` carried the five `core.audit.*` rows twice (the first piece appended instead
  of replacing); the planned duplicates are gone.
- **Built (R40, part)**: `audit_chain::platform` seals the platform chain from every `core.audit.seal` run under an
  advisory lock (the job engine has no platform-only schedule) and verifies it with the same walker (test
  `the_platform_chain_seals_and_verifies`). **To build (R40)**: its routes, which are `/{slug}/api/admin/audit-*`, and its
  verification and export rows take the platform admin's home tenant as `tenant_id` with `scope = 'platform'`.
- **To build (R10-R14, touch)**: `touchMode` is a profile attribute read by an every-collection effect hook in
  `core-metadata`'s `finish` stage (post-write, in the write's own transaction), from the compiled profile bundle
  the actor's authorization already carries; `audit_touch_window` rows coalesce reads (R12).
- **To build (R18, the static catalog)**: `kn_audit::catalog` and `DetailsSchemas` are vendored constants of the
  release (rule 3 has no registry here). A tenant's `custom.*` types cannot join that table at run time, so the
  recommended design is a separate tenant table `audit_custom_type` read in the write's own transaction (a
  `custom.*` name never reaches the static catalog; `audit-records` resolves the entry by `(tenant, name)` and
  validates `details` against the row's schema), with a `ConfigChanged` handler for any cache.


## Implementation outcomes (fourth piece, 2026-12-16)

Built: `Target::record` and `Target::flow_run` (R10, R15); `sampleRows` applied by `Walker::sample_rows` over one
budget across classes (R34); the touch hook `core_metadata::touch::Touch` (R10, R11, R14), `profiles.touchMode`
(`profile.touch_mode`), `touch.flow-step` from an approval decision and the approval step's `touch` option (R13);
`POST /api/audit-records`, `/api/audit-custom-types` and the flow tool `audit.record` (R17, R18); the `redacted`
attribute of `audit-events` (R20); the `kn_audit_*` metrics (R43). Tests: `via_carries_module_and_kind`,
`every_amr_value_has_a_kind`, `a_touch_rolls_back_with_its_write` and the others of the inventory rows;
acceptance `audit-touch.spec.ts` and two cases of `audit-events.spec.ts` (written, not run).

Decisions and spec changes:

- **Tenant types are a tenant table, not `event-types` rows.** `audit_custom_type` (migration `0311`), managed by
  `/api/audit-custom-types` (`CUSTOMIZE_APPLICATION`), as the third piece recommended. A `custom.*` name resolves
  to the template entry `kn_audit::catalog::CUSTOM`; the audit writer reads the row by `(tenant, name)` in the
  transaction that stores the event, for its category, severity and chain class, and refuses an event whose type
  is gone for good. `AuditEvent` carries its own `event_type`; the entry's `name` is `custom.*` for these.
  There is no rename and no narrowing (a type is created or deleted): `409 IN_USE` while rows of the type exist.
- **A type's `detailsSchema` subset** is checked at save (`record::schema_problem`): `type` (object, string,
  integer, number, boolean), `properties`, `required`, `additionalProperties`, `enum`, `maxLength`,
  `maximum`, `minimum`, `format` (`uuid`, `date-time`), `description`, `title`; the root is an object. `details`
  are validated by the route (and the tool) against it; the writer holds the 8 KiB bound.
- **Touch is an every-collection effect hook** bound after the collection's own effects, plus a delete guard
  (`prepare` enqueues the delete's touch). It acts on user collections, for a `User` actor, never inside a
  cascade. The marked profile is read from the actor's active assignment at the bound node (the strongest
  `touchMode` among them). `run` of the details is not set: the pipeline's request does not carry the run id.
  A flow's `record.*` tool writes as the run's actor, so (c) is the same check.
- **The approval decision's touch** names the process id as `flow`, the request id as `run` and the step name;
  the `touch` option is a property of the approval process step (`approval-process.v1`), not of every flow
  state kind: the approval step is the one step that waits for a person today.
- **`audit.record`** is a `StepTool` in `record_tools/audit_record.rs` (the one module that builds a run
  identity): the run's actor needs `WRITE_AUDIT` in the step's transaction; output `{id}`.
- **`audit-events.redacted` is a boolean** over the generated column `audit_event.redacted_any`
  (`cardinality(redacted) > 0`): the redacted members stay in `redacted` (not served).
- **Metrics** are OpenTelemetry instruments of `audit_chain::metrics`: `kn.audit.blocks`, `kn.audit.seal_failures`,
  `kn.audit.seal_seconds`, `kn.audit.chain_failures`, `kn.audit.redactions` (exported as `kn_audit_*`).
- **The `ERASURE` write source and `erasureDeleteAllowed`** are p10/08's (no write-source concept exists in the
  pipeline until it is built); nothing here changes them.
- **Remaining**: R12 (`touch.record-read`, with `audit_touch_window`, needs the record get path to call a hook
  after its read); R16 (the `kn-core.audit` port schema, core's internal route and the `kn-module` client); R20's
  trail check; R40's admin routes and export (`audit_chain::platform` already seals and verifies the chain; the
  routes bind the platform admin's home tenant as `tenant_id` with `scope = 'platform'`).

## Implementation outcomes (fifth piece, 2026-12-16)

Built: `touch.record-read` (R12), the `kn-core.audit` port with `kn_module::audit` (R16), a record's trail check
(R20) and the platform admin routes and export (R40). Tests: kn-core `authz_it::touch::a_record_get_coalesces_to_one_touch_per_window`,
`a_records_trail_needs_read_of_the_record`; kn-core `core_api::records::trail_tests::a_trail_names_one_record`;
kn-module `audit::tests::record_port_uses_the_call_actor`; acceptance `audit-touch.spec.ts` (two cases added),
`platform/` none: `acceptance/api/tests/platform-audit-chain.spec.ts` (written, not run).

Decisions and spec changes:

- **R12 windows.** A record get by a `User` actor under a `reads-and-writes` profile calls `Gate::record_read` after
  the response is decided (the same post-commit point as the ancestor-read audit, p9/06 R57), in its own transaction.
  `touch::record_read` upserts `audit_touch_window` by (tenant, user, record): a new or expired window emits a
  `first` event (p2/11 `Coalescing::first`) and later reads in the window only bump `repeats`. A list and a 404
  emit nothing. The window length is `audit.touch.read-window-seconds` (10..86400, default 600). The `closed`
  event (carrying `repeats`) is emitted when the next read finds the window expired, or by `touch::close_due`,
  which the `core.audit.seal` job runs per tenant, so a window never stays open for a user who stops reading.
  The closed event's actor kind is `person`: the window row stores the actor id only.
- **R16 port.** Core serves `kn-core.audit` in process: `core_modules::ports::CorePort`, wired into
  `ModulesState::with_core_port`, is called by `ports::call` for any port whose provider is `kn-core`, after the
  same consent, deadline and requester checks as a module-provided port. Ops: `record` (the type, optional
  target, details) and `define` (a type of the module's own). The actor is the install's service principal
  (kind `service`, `via.module` from the call), never an input member. **Spec change:** a module's `event-types`
  rows may not be audit entries (p4/05 C20), so a module's audit types are `audit_custom_type` rows with the new
  `owner_module` column (migration `0313`): only that module records them; a tenant's `audit-records` route, the
  `audit.record` tool and the type delete never reach a module-owned type; a name taken by a tenant or another
  module is `409`; a type that is not the caller's is a plain `400` so a name's owner is not probed.
- **R20.** The trail check lives in `core_api::records::perform` for `audit-events` (the one generic list path):
  when the filter names `targetType` `record` with a collection and an id, `record_extension::Reader::readable` must
  contain the id, else `404`, the same answer as for a missing record or an unreadable collection.
- **R40.** The nine routes are the tenant handlers parameterized by `Scope`; the platform scope admits a platform
  admin (an `Amr::Oidc` caller when it acts for another) and binds the admin's home tenant for the verification and
  export rows (`scope = 'platform'`). The export builder and the verify job read `platform_audit_*` for that scope;
  the manifest's `tenantId` is the nil uuid. `sampleRows` now applies to the platform walk.
- **p10/14 build fix.** `Amr::Impersonation` made three core-authz matches non-exhaustive; they treat it as `Delegated`
  where an initiator is refused.
- **Erasure (p10/08).** `erasureDeleteAllowed` is forced false for a ledger collection
  (`core-storage::definition`, `erasure_delete_allowed && ledger.is_none()`); erasure redacts audit rows through
  `audit_chain::cli::redact_in` and writes `audit-row.redacted` as the `ERASURE` source. No change here.
- **Remaining:** none for this slice.
