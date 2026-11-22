# kn-files — agent guide

`kn-files/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). Read the root
[`CLAUDE.md`](../CLAUDE.md) first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-files. Paths
below are relative to `kn-files/` unless they start at the kn-dev root. The approved behavior is
[Phase 6 slice 04](../specs/p6/04-files-attachments.md).

kn-files is files attached to records: a **native platform distribution module** (spec C1) built
on `kn-module`. Core calls its four routes at its native address for every tenant; its port
`kn-files.attachments` serves tenant modules (C9); core's scheduler runs its per-tenant job
`sweep` (C12). The bytes never pass through kn-files: a client `PUT`s to a presigned upload link
and downloads from a presigned link, both on the S3-compatible store's own site (C3, C8). Each
call's verified tenant and caller decide what it may see, through core's record-access check
(C6). It owns the schema `files` (rows, its audit queue).

**Security path, whole** (rule 10, spec §7): `kn-files/` and kn-dev `kn-protocol/modules/kn-files/`.
A PR that touches either waits for Craig's review.

## Package map

| Path | Owns | Spec |
|---|---|---|
| `crates/kn-files/src/lib.rs` | `service(bootstrap, config, topology, binary, migrate_command)`, `SERVICE_NAME` (`files`), `SERVICE_NAMES`, `BUILD` | C1 |
| `src/config.rs` | `VARS` (`KN_CORE_INTERNAL_URL`, the probe listener and the `kn-module` variables; any other `KN_FILES_*` is refused), `Config`, `Topology`, the native `ModuleConfig` | C1 |
| `src/api.rs` | the four routes (`attachments`, `attachment`, `completions`, `download-links`): JSON:API bodies and errors, `Cache-Control: no-store`; a call with no member is `403` | §1, C2 |
| `src/ports.rs` | the port's six operations; the principal is the signed `caller.sub` of a `SERVICE` caller (`Creator::Module`), never the body's `tenantModule`; `port_error` maps every `FilesError` to a `Files.*` name | C9 |
| `src/ops.rs` | `Files`: create, complete, get, list, download link, delete, `finish` (object, then row), `parent_gone`; `FilesError` | §1 |
| `src/attachments.rs` | the `files.attachment` SQL, every statement in a `TenantTx` | §2 |
| `src/core.rs` | `Core`: core's internal API with a deadline on every call (record access, `exists`, tenants, receipt lookup, the store credential read) | C6, rule 8 |
| `src/store.rs`, `store/s3.rs`, `store/sigv4.rs` | `ObjectStore` (the port), the one S3 adapter that signs SigV4 itself, `ObjectKey` (`t/<tenant>/a/<attachment>`, ids only) | C3, C5, C8 |
| `src/store/selftest.rs`, `store/slot.rs` | the self-test (checksum, conditional `PUT`, `404` on a missing key) and `StoreSlot`, rebuilt only from a `ConfigChanged` delivery | C3, C4 |
| `src/settings.rs` | the `files.*` settings and their readers; the site check of the public endpoint against every platform origin | C3, C4 |
| `src/sniff.rs`, `src/names.rs` | content sniffing and the allow-list; file-name cleaning and `Content-Disposition` | C10 |
| `src/consumer.rs` | the durable `kn-files-record-deletes` on `KELTA_RECORDS`: a `DELETED` change moves its parent's rows to `DELETING` | C11 |
| `src/sweep.rs` | the per-tenant job `sweep`: parents, expiry, finish, compare, each bounded, under a budget that ends before the assertion | C12 |
| `src/audit.rs` | the audit queue in schema `files` (outbox, partitions, pending pass): no name, digest, key or link in any event | Events |
| `src/wiring.rs` | `BASE_PATH` (`/modules/kn-files`), the router, the config task, the module task, `CoreTenants`, the relay, the pending pass, the consumer task, health | C1, C4 |
| `src/migrate.rs` | `MIGRATE_COMMAND`, the schema `files`, the steps `provision-files-consumer` and `seed-files-module` | C1 |
| `src/it.rs` and each module's `it.rs` | the integration harness: a migrated database, core's stand-in, `MemoryStore`, the module through `kn-module`'s test platform | Test map |
| `crates/kn-files/module` | a link to kn-protocol `modules/kn-files/` (`monorepo/symlinks.txt`): the manifest, the package and the built UI bundle | C1, C15 |
| `crates/kn-files/build.rs` | embeds the bundle: one `include_bytes!` per file `ui/ui-manifest.json` lists | C15 |
| `crates/kn-files/kn-conformance.json` | the kit's fixtures | C15 |
| `ui/` | the `kn-files.attachments` component on `@kn/shell-api`, built into kn-protocol `modules/kn-files/ui/` | C15 |
| `Dockerfile` | the split image (module calls on 8080, health on 8081) | C1 |

## Rules

- **The caller is the call's.** Tenant and principal come from the verified call only; every
  parent check asks core (C6) with the call's own assertion. `404` before `403`: a record the
  caller cannot read is `404`, one it cannot edit is `403`.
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

## Tests

From the kn-dev root:

```bash
eval "$(scripts/test-db.sh up)"
cargo nextest run --locked -j 8 -p kn-files     # unit, integration, the conformance kit in process
cargo clippy --locked --all-targets -p kn-files -- -D warnings
pnpm --filter @kn/files-ui run typecheck && pnpm --filter @kn/files-ui run test
```

After a change under `ui/src/`, rebuild the bundle into kn-protocol `modules/kn-files/ui/`, run
`node kn-protocol/scripts/module-packages.mjs` and update the manifest's `ui.manifest.sha256`;
`package::tests` fail until both pins match. A changed bundle is a new module version.

## Operations

[`.claude/docs/operations.md`](.claude/docs/operations.md): the store settings, the bucket's key
policy and CORS, what each `424` means, the consumer and the sweep.
