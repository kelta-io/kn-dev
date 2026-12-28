# Tenant migration converter

The operator-only binary implements the first Phase 7 source-contract increment ([P7.01](../../../specs/p7/01-tenant-converter.md)).

## Source inspection

Build with `cargo build -p kn-migrate-from-kelta`. Use the independently replayed synthetic source fixture under `acceptance/migration` to inspect the source. Its fixture-only `KN_MIGRATION_SOURCE_DSN` and `KN_MIGRATION_TARGET_DSN` variables must refer to loopback databases named `kn_migration_source` and `kn_migration_target` with the dedicated fixture logins. The harness passes the `--synthetic` flag explicitly. The converter uses one repeatable-read, read-only source snapshot on a dedicated reader with no table write grants. A real restored-clone inspection uses a protected deployment descriptor, strict TLS and independently verified source deployment identity. See the [in-cluster build and restore inspection runbook](ops/restore-inspection.md).

```sh
kn-migrate-from-kelta inspect --source-tag migration-source/v227-8c7ea76 --tenant migration-alpha --synthetic
```

An inspection reports aggregate table census counts and classifications after validating supported Flyway history, the exact tagged worker public table/column/FK catalog, the selected tenant and its physical data tables, and scoped FK references. The schema manifest derives exclusively from synthetic SQL replay of the tagged worker migrations. `source-history-v227.json` contains separately checked Flyway CRC32 manifests for the fresh and production-baseline history paths. Source database rows, tenant identities and credentials do not appear in the report. Physical collection labels use generic ordinals.

The machine-readable report contract is `contracts/report.schema.json`. Exit zero with `status: ready` means the source inspection passed. It always has `migrationReady: false`, since this increment cannot produce a migration acceptance pass. `plan` identifies required mappings, validates aggregate identity input compatibility and checks the approved KN target catalog, all pinned core/identity/files/notify SQLx migration histories and selected slug collision. Every plan remains blocked until mappers are implemented. `import` and `activate` return `STAGE_NOT_IMPLEMENTED` without connecting to a database. `export` and `verify` also refuse normal migration operation. The explicitly synthetic diagnostic artifact mode below only tests private export and integrity verification foundations.

## Data-only import into a configured tenant (P7.03)

Built with `--features configured-target`, and only with `--synthetic`: importing a real source stays refused. The target is a tenant whose configuration and modules were applied through the API and which an operator then suspended ([P7.03](../../../specs/p7/03-data-only-import.md)).

```sh
kn-migrate-from-kelta export --synthetic --source-tag <tag> --tenant <old slug> --mapping mapping.json --artifact run.knm --artifact-key-file key
kn-migrate-from-kelta plan   ... --target-tenant <new slug>
kn-migrate-from-kelta import ... --target-tenant <new slug> --approval <dataImport.approval of the plan report>
kn-migrate-from-kelta verify ... --target-tenant <new slug>
```

- `export` reads the mapping, because only the tables it imports leave the source. Every other command takes the same mapping file.
- `plan` writes nothing. Its report lists each table's disposition and counts, the target fields left empty, and the profile each user gets: read it before you approve it.
- `import` writes in batches of 250 rows. Run the same command again after a crash; it goes on from its checkpoint.
- `verify` reads the target back and waits for the search index. Only then does the API allow `SUSPENDED` to `ACTIVE` (`409 IMPORT_IN_PROGRESS` before).
- `abandon` ends a run for good: the tenant can then only be decommissioned.

The mapping file's contract is `contracts/data-mapping.schema.json`. The file names a tenant's collections, so it never belongs in this repository. `KN_MIGRATION_TARGET_DSN` is the application role's connection, as for the rehearsals.

| Code | What to do |
|---|---|
| `UNMAPPED_SOURCE`, `UNMAPPED_COLUMN`, `REQUIRED_FIELD_UNMAPPED`, `PROFILE_UNBOUND` | Complete the mapping, then export again. |
| `REFERENCE_NOT_IMPORTED`, `ENUM_VALUE_UNLISTED`, `VALUE_NOT_EXACT` | Correct the mapping or the source; `rows` and `firstRow` say how many and where. |
| `BIND_NO_MATCH`, `BIND_NOT_UNIQUE`, `EXISTING_USER` | The target lacks the row to bind to, or already has the user. |
| `ACCESS_TOKEN_EXISTS` | Another tenant of this platform holds one of the source's access tokens, from an earlier import: abandon that run. |
| `TARGET_NOT_SUSPENDED`, `TARGET_NOT_QUIET`, `TARGET_NOT_EMPTY` | Suspend the tenant, let its work finish, or start on a new tenant. |
| `TARGET_CHANGED`, `PLAN_CHANGED`, `MAPPING_CHANGED` | Restore the planned configuration or file, or start on a new tenant. |
| `TARGET_DIFFERS`, `SOURCE_COUNT_DIFFERS` | `verify` failed. Do not reactivate; abandon the run. |

## Remaining converter work

- Operator deployment and actual source descriptor verification against a fresh approved restore.
- Complete version-specific mappers, durable UUIDv7 mapping and migration journal, checked provisioner and import stages, source/target canonical reconciliation, and protected credentials/attachments.
- Independently attested target image/module deployment and readiness/authorization checks.
- Rehearsal, tenant integration tests and authorized activation/cutover after all prerequisite gates.

No target writes or production source connections are admitted by this increment.


## Synthetic encrypted artifact foundation

Only the loopback synthetic fixture can produce a partial artifact. It contains the selected tenant's explicit core metadata/identity projection and verified physical records, excluding email verification/reset tokens and all ephemeral session data. Other module, settings, protected-field transformations, audit history, object storage and source-to-target reference mappings are not yet exported. It is never a plan-approved real migration artifact.

Supply a fresh one-purpose 32-byte key through a private file (0600 or otherwise inaccessible to other users, never on the command line). Place the artifact in a private 0700 directory. The path must not exist. The writer uses a bounded AES-256-GCM authenticated frame format with a random run UUIDv7, fresh nonces and authenticated frame ordinals. The private header binds exact source tag/commit/history/schema, snapshot and tenant identity, and target distribution/commit. Each row receives its own UUIDv7 mapping persisted in the immutable encrypted artifact. The final authenticated manifest records per-dataset counts and SHA-256 digests plus the overall payload digest. The reader recomputes those values, enforces mapping uniqueness, verifies the selected logical ownership projection and rejects missing, reordered, foreign-key-invalid or tampered frames. It is independent of the exporter's in-memory counts. No target DB writes occur in this mode.

```sh
kn-migrate-from-kelta export --synthetic --source-tag migration-source/v227-8c7ea76 --tenant migration-alpha --artifact /private/fixture/run.knm --artifact-key-file /private/fixture/key
kn-migrate-from-kelta verify --synthetic --source-tag migration-source/v227-8c7ea76 --tenant migration-alpha --artifact /private/fixture/run.knm --artifact-key-file /private/fixture/key
```

The private frame format is described in `contracts/diagnostic-artifact.schema.json`. See [mapping coverage](mapping-coverage.md) for all source resource groups that remain blocked.

The emitted partial artifact is still a blocked migration report: export emits `PARTIAL_SYNTHETIC_EXPORT` and `MAPPERS_NOT_IMPLEMENTED`, and verifying its integrity emits `TARGET_VERIFICATION_NOT_IMPLEMENTED`. The report's `diagnosticArtifact.integrityVerified` only refers to the private file. The durable target journal, actual canonical transfer and independent target readback remain required. The normal source descriptor mode cannot export this file or connect to a destination for mutation.

The synthetic verifier also returns `identityProjection` with aggregate counts of projected profiles, users, password credentials, password histories, password policy, PATs and explicitly skipped malformed revoked/expired PATs. Its typed projection uses the same artifact identities and preserved authentication timestamps, while unsupported identity data returns a sanitized blocker. The report is source mapping evidence. The separate synthetic target rehearsal tests supported insertion and readback; general package authorization, login and bearer acceptance are still required. See [mapping coverage](mapping-coverage.md).

The synthetic-only v5 artifact extends the private dataset census with source authorization rows. The test target identity stage admits custom profiles and explicit held API_ACCESS only; unsupported grants/rules/groups and seeded profile adoption block. A separate target identity-module migration history commitment, transaction and receipt are required. See [mapping coverage](mapping-coverage.md) and the acceptance harness documentation. Actual target activation and real import remain closed.

The synthetic v5 artifact authenticates the physical dataset-to-source-collection correspondence, including empty collections. Previously generated v4 and earlier synthetic artifacts require a new fixture export before target rehearsal.

The v5 artifact authenticates an explicit or implicit-default V227 password policy. The test-only target identity stage maps nine tenant guard settings through the normal metadata validator, commits the projection with its private provenance and stable identities, and verifies the actual effective values and inherited history-refusal limit. Unsupported source MFA or policy values remain blockers. No actual activation or real import follows the synthetic verification.
