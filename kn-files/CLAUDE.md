# kn-files — agent guide

`kn-files/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). Read the root
[`CLAUDE.md`](../CLAUDE.md) first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-files. Paths
below are relative to `kn-files/` unless they start at the kn-dev root. The approved behavior is
[Phase 6 slice 04](../specs/p6/04-files-attachments.md).

kn-files is files attached to records: a **native platform distribution module** (spec C1) built
on `kn-module`. Core calls its five routes at its native address for every tenant; its port
`kn-files.attachments` serves tenant modules (C9); core's scheduler runs its per-tenant job
`sweep` (C12). A client `PUT`s to a presigned upload link on the S3-compatible store's own site
(C3), and a reader downloads through kn-files' own `content` route, which streams the stored bytes
without buffering them (kn-dev spec p4/16 C9); `download-links` still answers presigned links for
other callers (C8). Its UI is data: the package's view `kn-files.attachments` (catalog parts over
module-route sources; spec p4/16), with no UI code. Each
call's verified tenant and caller decide what it may see, through core's record-access check
(C6). It owns the schema `files` (rows, its audit queue).

**Security path, whole** (rule 10, spec §7): `kn-files/` and kn-dev `kn-protocol/modules/kn-files/`.
A PR that touches either waits for Craig's review.

## Package map

| Path | Owns | Spec |
|---|---|---|
| `crates/kn-files/src/lib.rs` | `service(bootstrap, config, topology, binary, migrate_command)`, `SERVICE_NAME` (`files`), `SERVICE_NAMES`, `BUILD` | C1 |
| `src/config.rs` | `VARS` (`KN_CORE_INTERNAL_URL`, the probe listener and the `kn-module` variables; any other `KN_FILES_*` is refused), `Config`, `Topology`, the native `ModuleConfig` | C1 |
| `src/api.rs` | the five routes (`attachments`, `attachment`, `completions`, `download-links`, `content`): JSON:API bodies and errors, `Cache-Control: no-store`; a call with no member is `403`. The list answers `meta.editable` (core's record-access `update` on the parent: the view shows upload and delete only then); `content` streams a stored attachment (`responseMode: stream`, `Content-Length`, `Content-Disposition: attachment`) after the read check | §1, C2; p4/16 C9 |
| `src/ports.rs` | the port's six operations; the principal is the signed `caller.sub` of a `SERVICE` caller (`Creator::Module`), never the body's `tenantModule`; `port_error` maps every `FilesError` to a `Files.*` name | C9 |
| `src/ops.rs` | `Files`: create, complete, get, list, `editable`, download link, `content` (the row's read check, then the store's stream; a size that differs from the row's is `FILES_STORE_UNAVAILABLE`), delete, `finish` (object, then row), `parent_gone` / `parents_gone` (many parents of one collection, one transaction); `FilesError` | §1 |
| `src/attachments.rs` | the `files.attachment` SQL, every statement in a `TenantTx` | §2 |
| `src/core.rs` | `Core`: core's internal API with a deadline on every call (record access, `exists`, tenants, receipt lookup, the store credential read) | C6, rule 8 |
| `src/store.rs`, `store/s3.rs`, `store/sigv4.rs` | `ObjectStore` (the port; `get_stream`, an `ObjectStream` read chunk by chunk under a read timeout, no total one), the one S3 adapter that signs SigV4 itself, `ObjectKey` (`t/<tenant>/a/<attachment>`, ids only) | C3, C5, C8 |
| `src/store/selftest.rs`, `store/slot.rs` | the self-test (checksum, conditional `PUT`, `404` on a missing key) and `StoreSlot`, rebuilt only from a `ConfigChanged` delivery | C3, C4 |
| `src/settings.rs` | the `files.*` settings and their readers; the site check of the public endpoint against every platform origin | C3, C4 |
| `src/sniff.rs`, `src/names.rs` | content sniffing and the allow-list; file-name cleaning and `Content-Disposition` | C10 |
| `src/consumer.rs` | the durable `kn-files-record-deletes` on `KELTA_RECORDS`, filters `kelta.record.changed.>` and `kelta.record.erased.>` (never `kelta.record.purged.>`): a `DELETED` change moves its parent's rows to `DELETING`; a `records.erased` (kn-dev spec p9/12 R47: an offboarding's erasure of 1–500 purged records of one collection) does the same for each id, in one `TenantTx`, reason `parent-deleted`; kn-dev spec p10/08 R15 adds `attachments` (and `mode`, `request` or `policy`) to the payload and the consumer acts only when `attachments` is not `false`. Subject, `X-Tenant-Id` and envelope must name one tenant, else acked unread. Tests: `consumer::it::{records_erased_deletes_each_parent, records_erased_acts_only_when_attachments_is_true, records_purged_is_not_subscribed}` | C11; p9/12 R47 |
| `src/sweep.rs` | the per-tenant job `sweep`: parents, expiry, finish, compare, each bounded, under a budget that ends before the assertion | C12 |
| `src/audit.rs` | the audit queue in schema `files` (outbox, partitions, pending pass): no name, digest, key or link in any event | Events |
| `src/wiring.rs` | `BASE_PATH` (`/modules/kn-files`), the router, the config task, the module task, `CoreTenants`, the relay, the pending pass, the consumer task, health | C1, C4 |
| `src/migrate.rs` | `MIGRATE_COMMAND`, the schema `files`, the steps `provision-files-consumer`, `seed-files-module` and, last, kn-core's `retire-module-ui` (kn-dev spec p4/16 C7, C8: kn-files' migrate runs last in every topology, so every seeder's package is installed first) | C1 |
| `src/it.rs` and each module's `it.rs` | the integration harness: a migrated database, core's stand-in, `MemoryStore`, the module through `kn-module`'s test platform | Test map |
| `crates/kn-files/module` | a link to kn-protocol `modules/kn-files/` (`monorepo/symlinks.txt`): the manifest and the package (its view `kn-files.attachments`, routes, messages) | C1, C15 |
| `crates/kn-files/kn-conformance.json` | the kit's fixtures | C15 |
| `Dockerfile` | the split image (module calls on 8080, health on 8081) | C1 |

## The activity feed row (kn-dev spec p8/25 R22)

`kn-protocol/modules/kn-files/package/records/activity-sources.json` is the module's one `activity-sources` row, `file-attachments` (kind `entries`, `/modules/kn-files/attachments` with `filter[collection]` and `filter[record]`, `timeField` `createdAt`, `titleField` `name`, `actorField` `createdByUser`, `link` `/modules/kn-files/attachments/{id}/content`). `createdByUser` is a to-one `users` relationship on an attachment, served only when a user attached it (`api.rs` `creator_user`; a service or module creator has none). The listing is newest first. Test: `api::tests::a_users_file_names_who_attached_it`.

## Rules

- **The caller is the call's.** Tenant and principal come from the verified call only; every
  parent check asks core (C6) with the call's own assertion. `404` before `403`: a record the
  caller cannot read is `404`, one it cannot edit is `403`.
- **A delegated read is two-sided** (kn-dev spec p8/05 C9, p8/06 R7). The `GET` routes
  (`attachments`, `attachment`, `content`) declare `delegatedCallers`, so an agent's delegated
  token reaches them when its install consented (`permissions.delegated.moduleRoutes`) and holds
  `KN_FILES__USE` in `delegated.system`. kn-files never sees the token: core signs `caller.via`
  (the calling install's principal) into the assertion, record-access decides the user's grants
  intersected with that install's, and `Caller::actor()` audits it as `Actor::user_via`. Test:
  `api::it::delegated_call_audits_via`.
- **An attachment follows its record's node** (kn-dev spec p9/06 R51, R52). `files.attachment`
  has no `org_node_id` of its own: every parent check asks core with the call's assertion, whose
  `nid` is the caller's binding (`Caller::node()`), so a record outside the caller's reach is
  `404` and its attachments, downloads and content with it. The table is an exception in
  `it.rs` (convention `TreeScoped`) with that reason.
- **A failed check allows nothing.** A record-access or store failure is `424`
  (`FILES_ACCESS_UNAVAILABLE`, `FILES_STORE_UNAVAILABLE`), never allowed and never "gone"; the
  sweep stops the step instead.
- **No row goes before its upload link expires.** Delete, refusal, expiry and the consumer move a
  row to `DELETING`; `finish` deletes the object, then the row, only after `createdAt + upload TTL`.
  `DELETING` rows count toward the budget and the per-record count.
- **Secrets never print.** Links, object keys, the store credential and assertions are
  `Secret`s or redacted `Debug`; `it::tests::no_link_key_or_secret_in_any_log_or_span` checks it.
- **Settings change only from `ConfigChanged`** (rule 3): `wiring::on_settings` applies the
  delivery, then, for a platform event or `reloaded` only (the store reads platform values),
  rebuilds the store slot if what it is built from changed. A refusal logs its warning on the first
  rebuild and on each change of state, not on every rebuild (`store::slot::tests::a_refusal_warns_once_per_change`,
  `settings::it::a_setting_change_applies_from_config_changed`).
- **A purged record's files are held, an erased one's go** (kn-dev spec p9/12 R36, R47). An
  offboarding's purge (`records.purged`) is not subscribed: core's record-access answers for a
  purged record from its ledger, so the requester still reads its attachments and the sweep does
  not mark them `parent-gone`. Its erasure (`records.erased`, R37) deletes them as a record delete
  would. A changed filter list updates the existing durable in place on the next
  `provision-files-consumer` (`Work::durable` is create-or-update; kn-nats
  `work::it::durable_filter_change_updates_in_place`).

## Tests

From the kn-dev root:

```bash
eval "$(scripts/test-db.sh up)"
cargo nextest run --locked -j 8 -p kn-files     # unit, integration, the conformance kit in process
cargo clippy --locked --all-targets -p kn-files -- -D warnings
```

After a change under kn-protocol `modules/kn-files/package/`, run
`node kn-protocol/scripts/module-packages.mjs` (it rewrites `kn-package.json` and the manifest's
`package.sha256`); `package::tests` fail until the pin matches. A changed package is a new module
version (bump `Cargo.toml` and the manifest together).

## Operations

[`.claude/docs/operations.md`](.claude/docs/operations.md): the store settings, the bucket's key
policy and CORS, what each `424` means, the consumer and the sweep.
