# Tenant migration converter

The operator-only binary implements the first Phase 7 source-contract increment ([P7.01](../../../specs/p7/01-tenant-converter.md)).

## Source inspection

Build with `cargo build -p kn-migrate-from-kelta`. Use the independently replayed synthetic source fixture under `acceptance/migration` to inspect the source. Its fixture-only `KN_MIGRATION_SOURCE_DSN` and `KN_MIGRATION_TARGET_DSN` variables must refer to loopback databases named `kn_migration_source` and `kn_migration_target` with the dedicated fixture logins. The harness passes the `--synthetic` flag explicitly. The converter uses one repeatable-read, read-only source snapshot on a dedicated reader with no table write grants. A real restored-clone inspection uses a protected deployment descriptor, strict TLS and independently verified source deployment identity. See the [in-cluster build and restore inspection runbook](ops/restore-inspection.md).

```sh
kn-migrate-from-kelta inspect --source-tag migration-source/v227-8c7ea76 --tenant migration-alpha --synthetic
```

An inspection reports aggregate table census counts and classifications after validating supported Flyway history, the exact tagged worker public table/column/FK catalog, the selected tenant and its physical data tables, and scoped FK references. The schema manifest derives exclusively from synthetic SQL replay of the tagged worker migrations. `source-history-v227.json` contains separately checked Flyway CRC32 manifests for the fresh and production-baseline history paths. Source database rows, tenant identities and credentials do not appear in the report. Physical collection labels use generic ordinals.

The machine-readable report contract is `contracts/report.schema.json`. Exit zero with `status: ready` means the source inspection passed. It always has `migrationReady: false`, since this increment cannot produce a migration acceptance pass. `plan` identifies required mappings, validates aggregate identity input compatibility and checks the approved KN target catalog, all pinned core/identity/files/notify SQLx migration histories and selected slug collision. Every plan remains blocked until mappers are implemented. `export`, `import`, `verify`, and `activate` return `STAGE_NOT_IMPLEMENTED` without connecting to a database.

## Remaining converter work

- Operator deployment and actual source descriptor verification against a fresh approved restore.
- Complete version-specific mappers, durable UUIDv7 mapping and migration journal, checked provisioner and import stages, source/target canonical reconciliation, and protected credentials/attachments.
- Independently attested target image/module deployment and readiness/authorization checks.
- Rehearsal, tenant integration tests and authorized activation/cutover after all prerequisite gates.

No target writes or production source connections are admitted by this increment.
